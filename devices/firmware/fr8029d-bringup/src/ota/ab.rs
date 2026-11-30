//! Slot-bound installer for the shared resumable OTA receiver.
use core::task::{Poll, ready};
use sha2::{Digest, Sha256};

use super::{Error, Install, Medium, PAGE, Receiver, word};
use crate::{
    boot_journal::{self, Record},
    boot_policy::{BootAction, BootState, Image, Slot},
    ota_policy::crc_update,
};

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

    #[inline(never)]
    fn finish_step<M: Medium + boot_journal::Medium>(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
    ) -> Poll<Result<(), Error>> {
        let candidate = self.candidate(trusted)?;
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

        let scan = self.scan.get_or_insert_with(SlotScan::new);
        if ready!(scan.step(medium, candidate, page))? != word(&trusted[4..]) {
            return Poll::Ready(Err(Error::Invalid));
        }
        if publishing {
            let tail = ((candidate.length() - 1) % PAGE + 1) as usize;
            if page[tail..].iter().any(|&byte| byte != 0xff) {
                return Poll::Ready(Err(Error::Media));
            }
            let pending = record.state.stage(candidate).map_err(|_| Error::Invalid)?;
            boot_journal::append(medium, Some(record), pending).map_err(|_| Error::Media)?;
        }
        Poll::Ready(Ok(()))
    }
}

impl<M: Medium + boot_journal::Medium> Install<M> for AbInstall {
    fn begin(&mut self, medium: &mut M, trusted: &[u8; 40]) -> Result<u32, Error> {
        let candidate = self.candidate(trusted)?;
        let mut record = self.current(medium)?;
        if let BootAction::PersistAttempt {
            trial, fallback, ..
        } = record.state.boot_action()
        {
            match verify_slot(medium, trial, &mut [0; PAGE as usize]) {
                Ok(_) => return Err(Error::Pending),
                Err(Error::Invalid) => {
                    // The supervisor fell back from these invalid bytes. Clear
                    // the pending record before a resend can make them bootable.
                    record = boot_journal::append(medium, Some(record), BootState::new(fallback))
                        .map_err(|_| Error::Media)?;
                }
                Err(error) => return Err(error),
            }
        }
        self.start_generation = Some(record.generation);
        Ok(candidate.slot().physical_range().start)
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
    ) -> Poll<Result<(), Error>> {
        let result = self.finish_step(medium, trusted, transfer);
        if result.is_ready() {
            self.scan = None;
        }
        result
    }

    fn cancel_finish(&mut self) {
        self.scan = None;
    }
}

#[inline(never)]
fn verify_slot(
    medium: &mut impl Medium,
    image: Image,
    page: &mut [u8; PAGE as usize],
) -> Result<u32, Error> {
    let mut scan = SlotScan::new();
    loop {
        if let Poll::Ready(result) = scan.step(medium, image, page) {
            return result;
        }
    }
}

#[derive(Debug)]
struct SlotScan {
    digest: Sha256,
    crc: u32,
    offset: u32,
}

impl SlotScan {
    fn new() -> Self {
        Self {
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
        // Limit each foreground poll to 2 KiB before the radio runs again.
        let end = (self.offset + 8 * PAGE).min(image.length());
        let base = image.slot().physical_range().start;
        while self.offset < end {
            medium.read(base + self.offset, page)?;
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
