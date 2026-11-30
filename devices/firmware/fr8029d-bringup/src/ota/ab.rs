//! Slot-bound installer for the shared resumable OTA receiver.
use core::task::{Poll, ready};
use sha2::{Digest, Sha256};

use super::{Error, Install, Medium, PAGE, Receiver, SECTOR, word};
use crate::{
    boot_journal::{self, Record},
    boot_policy::{BootAction, BootState, Image, Slot},
    ota_policy::crc_update,
};

// Historical board traces put the current journal read at about 2.7 ms.
const JOURNAL_READ_US: u32 = 5_000;
const VERIFY_US: u32 = 12_000;
// Puya P25Q80U Table 5-4: 20 ms maximum for one sector erase and 3 ms
// for one page program. Allow time for the commands and protection changes.
const ERASE_US: u32 = 23_000;
const PROGRAM_US: u32 = 5_000;
// An append reloads the current record, checks all 4 KiB of the erased
// sector (in small reads), and verifies both programs.
const JOURNAL_APPEND_US: u32 = ERASE_US + 2 * PROGRAM_US + 12_000;

/// Install into the slot opposite the confirmed running application.
#[derive(Debug)]
pub struct AbInstall {
    running: Slot,
    start_generation: Option<u32>,
    scan: Option<SlotScan>,
}

impl<M> Receiver<M, AbInstall> {
    /// Pin the download to the approved bytes and the opposite application slot.
    ///
    /// The board supplies the executing slot from its linked entry and must
    /// serialize writes to the boot journal and application slots.
    pub const fn new_ab(medium: M, running: Slot, trusted: [u8; 40]) -> Self {
        Self {
            medium,
            install: AbInstall {
                running,
                start_generation: None,
                scan: None,
            },
            trusted,
            transfer: None,
        }
    }
}

impl AbInstall {
    fn candidate(&self, trusted: &[u8; 40]) -> Result<Image, Error> {
        let slot = match self.running {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        };
        let mut digest = [0; 32];
        digest.copy_from_slice(&trusted[8..]);
        Image::new(slot, word(trusted), digest).map_err(|_| Error::Invalid)
    }

    fn current(&self, medium: &mut impl boot_journal::Medium) -> Result<Record, Error> {
        let record = boot_journal::load(medium)
            .map_err(|_| Error::Media)?
            .ok_or(Error::Invalid)?;
        if record.state.confirmed().slot() != self.running {
            return Err(Error::Invalid);
        }
        Ok(record)
    }

    fn scan(&mut self, purpose: ScanPurpose, generation: u32) -> &mut SlotScan {
        let identity = (purpose, generation);
        if self
            .scan
            .as_ref()
            .is_some_and(|scan| scan.identity != identity)
        {
            self.scan = None;
        }
        self.scan.get_or_insert_with(|| SlotScan::new(identity))
    }

    fn scan_is(&self, purpose: ScanPurpose, generation: u32) -> bool {
        self.scan
            .as_ref()
            .is_some_and(|scan| scan.identity == (purpose, generation))
    }

    #[inline(never)]
    fn begin_step<M: Medium + boot_journal::Medium>(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        let candidate = self.candidate(trusted)?;
        if !permit_work(JOURNAL_READ_US) {
            return Poll::Pending;
        }
        let mut record = self.current(medium)?;
        if let BootAction::PersistAttempt {
            trial, fallback, ..
        } = record.state.boot_action()
        {
            if !self.scan_is(ScanPurpose::ClearTrial, record.generation) {
                if !permit_work(VERIFY_US) {
                    return Poll::Pending;
                }
                let scan = self.scan(ScanPurpose::Begin, record.generation);
                return match ready!(scan.step(medium, trial, &mut [0; PAGE as usize])) {
                    Ok(_) => Poll::Ready(Err(Error::Pending)),
                    Err(Error::Invalid) => {
                        // Clear an invalid trial before a resend can make it bootable.
                        scan.identity.0 = ScanPurpose::ClearTrial;
                        Poll::Pending
                    }
                    Err(error) => Poll::Ready(Err(error)),
                };
            }
            if !permit_work(JOURNAL_APPEND_US) {
                return Poll::Pending;
            }
            record = boot_journal::append(medium, Some(record), BootState::new(fallback))
                .map_err(|_| Error::Media)?;
        }
        self.start_generation = Some(record.generation);
        Poll::Ready(Ok(candidate.slot().physical_range().start))
    }

    #[inline(never)]
    fn finish_step<M: Medium + boot_journal::Medium>(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let candidate = self.candidate(trusted)?;
        if !permit_work(JOURNAL_READ_US) {
            return Poll::Pending;
        }
        let record = self.current(medium)?;
        let publishing = transfer.is_some();
        let mut replay_page;
        let page = if let Some((received, page)) = transfer {
            if Some(record.generation) != self.start_generation || received != candidate.length() {
                return Poll::Ready(Err(Error::Invalid));
            }
            page
        } else {
            if !matches!(record.state.boot_action(), BootAction::PersistAttempt { trial, .. } if trial == candidate)
            {
                return Poll::Ready(Err(Error::Invalid));
            }
            replay_page = [0; PAGE as usize];
            &mut replay_page
        };

        if publishing && self.scan_is(ScanPurpose::PublishTrial, record.generation) {
            if !permit_work(JOURNAL_APPEND_US) {
                return Poll::Pending;
            }
            let pending = record.state.stage(candidate).map_err(|_| Error::Invalid)?;
            boot_journal::append(medium, Some(record), pending).map_err(|_| Error::Media)?;
            return Poll::Ready(Ok(()));
        }
        if !permit_work(VERIFY_US) {
            return Poll::Pending;
        }
        let scan = self.scan(ScanPurpose::Finish, record.generation);
        if ready!(scan.step(medium, candidate, page))? != word(&trusted[4..]) {
            return Poll::Ready(Err(Error::Invalid));
        }
        if publishing {
            let tail = ((candidate.length() - 1) % PAGE + 1) as usize;
            if page[tail..].iter().any(|&byte| byte != 0xff) {
                return Poll::Ready(Err(Error::Media));
            }
            scan.identity.0 = ScanPurpose::PublishTrial;
            return Poll::Pending;
        }
        Poll::Ready(Ok(()))
    }
}

impl<M: Medium + boot_journal::Medium> Install<M> for AbInstall {
    fn poll_begin(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        let result = self.begin_step(medium, trusted, permit_work);
        if result.is_ready() {
            self.scan = None;
        }
        result
    }

    fn data_fits(
        &self,
        received: u32,
        end: u32,
        size: u32,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> bool {
        let before = received / PAGE;
        let after = if end == size {
            end.div_ceil(PAGE)
        } else {
            end / PAGE
        };
        let pages = after - before;
        let sectors = after.div_ceil(SECTOR / PAGE) - before.div_ceil(SECTOR / PAGE);
        pages == 0 || permit_work(pages * PROGRAM_US + sectors * ERASE_US)
    }

    fn first_page(&self, trusted: &[u8; 40], page: &[u8; PAGE as usize]) -> Result<(), Error> {
        self.candidate(trusted)?
            .validate_vectors(word(page), word(&page[4..]))
            .map_err(|_| Error::Invalid)
    }

    fn poll_finish(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let result = self.finish_step(medium, trusted, transfer, permit_work);
        if result.is_ready() {
            self.scan = None;
        }
        result
    }

    fn cancel_verification(&mut self) {
        self.scan = None;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScanPurpose {
    Begin,
    ClearTrial,
    Finish,
    PublishTrial,
}

#[derive(Debug)]
struct SlotScan {
    identity: (ScanPurpose, u32),
    digest: Sha256,
    crc: u32,
    offset: u32,
}

impl SlotScan {
    fn new(identity: (ScanPurpose, u32)) -> Self {
        Self {
            identity,
            digest: Sha256::new(),
            crc: u32::MAX,
            offset: 0,
        }
    }

    #[inline(never)]
    fn step(
        &mut self,
        medium: &mut impl Medium,
        image: Image,
        page: &mut [u8; PAGE as usize],
    ) -> Poll<Result<u32, Error>> {
        // The board reserves time for two page reads and their checksums.
        let end = (self.offset + 2 * PAGE).min(image.length());
        let base = image.slot().physical_range().start;
        while self.offset < end {
            // Failure to read is not evidence the staged image is corrupt.
            medium
                .read(base + self.offset, page)
                .map_err(|_| Error::Media)?;
            if self.offset == 0 {
                image
                    .validate_vectors(word(page), word(&page[4..]))
                    .map_err(|_| Error::Invalid)?;
            }
            let len = (end - self.offset).min(PAGE);
            self.digest.update(&page[..len as usize]);
            self.crc = crc_update(self.crc, &page[..len as usize]);
            self.offset += len;
        }
        if end < image.length() {
            return Poll::Pending;
        }
        let digest = core::mem::take(&mut self.digest).finalize();
        Poll::Ready(if digest[..] == image.sha256() {
            Ok(!self.crc)
        } else {
            Err(Error::Invalid)
        })
    }
}
