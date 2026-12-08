//! Slot-bound installer for the shared resumable OTA receiver.
use core::task::{Poll, ready};
use moteframe_ota::ImageScan;

use super::{
    CoreReceiver, ERASE_US, Error, FrNor, Install, Medium, PAGE, PROGRAM_US, Receiver, word,
};
use crate::{
    boot_journal::{self, Record},
    boot_policy::{BootAction, BootState, Image, Slot},
};

// Historical board traces put the current journal read at about 2.7 ms.
const JOURNAL_READ_US: u32 = 5_000;
const VERIFY_US: u32 = 12_000;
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

#[cfg(feature = "ota-release-auth")]
use moteframe_ota::release::{Policy, ReleaseReceiver, Runtime};
#[cfg(feature = "ota-release-auth")]
use p256::ecdsa::VerifyingKey;

/// Signed OTA for the FR8029D A/B layout.
#[cfg(feature = "ota-release-auth")]
pub type SignedAbReceiver<'key, M> = ReleaseReceiver<'key, M, AbInstall, { PAGE as usize }, 0>;

impl<M: Medium + boot_journal::Medium> Receiver<M, AbInstall> {
    /// Pin the download to the approved bytes and the opposite application slot.
    ///
    /// The board supplies the executing slot from its linked entry and must
    /// serialize writes to the boot journal and application slots.
    pub const fn new_ab(medium: M, running: Slot, trusted: [u8; 40]) -> Self {
        Self(CoreReceiver::with_policy(
            medium,
            AbInstall {
                running,
                start_generation: None,
                scan: None,
            },
            trusted,
        ))
    }

    /// Start A/B OTA with a provisioned release key and its sequence floor.
    ///
    /// The hardware owner supplies the verified running slot, board class,
    /// runtime and confirmed sequence. The layout and destination come from
    /// this board's A/B policy. Each connection must authenticate its release.
    #[cfg(feature = "ota-release-auth")]
    #[must_use]
    pub fn new_signed_ab(
        medium: M,
        running: Slot,
        class: [u8; 16],
        runtime: Runtime,
        current_sequence: u32,
        key: &VerifyingKey,
    ) -> SignedAbReceiver<'_, M> {
        let inactive = other_slot(running);
        let range = inactive.physical_range();
        let policy = Policy {
            class,
            layout: 2,
            runtime,
            inactive_slot: inactive as u8,
            roles: [true, true],
            current_sequence,
            image_length: crate::boot_policy::MIN_IMAGE_BYTES..=range.end - range.start,
        };
        ReleaseReceiver::new(Self::new_ab(medium, running, [0; 40]).0, policy, key)
    }
}

const fn other_slot(running: Slot) -> Slot {
    match running {
        Slot::A => Slot::B,
        Slot::B => Slot::A,
    }
}

impl AbInstall {
    fn candidate(&self, trusted: &[u8; 40]) -> Result<Image, Error> {
        let slot = other_slot(self.running);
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

impl<M: Medium + boot_journal::Medium> Install<M, { PAGE as usize }> for AbInstall {
    type Geometry = FrNor;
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
    image: ImageScan,
}

impl SlotScan {
    fn new(identity: (ScanPurpose, u32)) -> Self {
        Self {
            identity,
            image: ImageScan::new(),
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
        let base = image.slot().physical_range().start;
        for _ in 0..2 {
            let first = self.image.offset() == 0;
            self.image
                .read_page(medium, base, image.length(), page)
                .map_err(|_| Error::Media)?;
            if first {
                image
                    .validate_vectors(word(page), word(&page[4..]))
                    .map_err(|_| Error::Invalid)?;
            }
            if self.image.offset() >= image.length() {
                return Poll::Ready(self.image.verify(&image.sha256()));
            }
        }
        Poll::Pending
    }
}
