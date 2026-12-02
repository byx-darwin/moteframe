//! Optional P25Q80 staging and supervised trial selection for a board-supplied
//! A/B layout. Transport authorization, authenticated manifests, the durable
//! boot journal, vector validation, watchdog and CPU handoff belong to the board.
pub use super::boot::{BootMap, Vectors, prepare_boot};
#[cfg(all(target_arch = "arm", feature = "boot-watchdog"))]
pub use super::boot::{boot_verified, confirm_running};
#[cfg(target_arch = "arm")]
pub use super::journal::JournalFlash;
pub use super::journal::JournalStore;
use super::{PAGE, Partition, SECTOR};
use core::task::Poll;
pub use moteframe_ota::{Error, Geometry, ImageScan, Install, Medium, Receiver, manifest};

/// One board-approved descriptor. The manifest contains length, CRC-32 and SHA-256.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image {
    /// Physical application partition.
    pub area: Partition,
    /// Pinned manifest from the board's authenticated control path.
    pub manifest: [u8; 40],
}

impl Image {
    pub(super) fn length(self) -> u32 {
        let bytes = self.manifest;
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }

    pub(super) fn fits(self) -> bool {
        let len = self.length();
        len > 0 && len <= self.area.end - self.area.start
    }
}

fn overlaps(a: Partition, b: Partition) -> bool {
    a.start < b.end && b.start < a.end
}

/// Durable board journal state. A candidate may run once before confirmation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootState {
    /// Last accepted installation.
    Stable(Image),
    /// Download verified. The boot supervisor has not tried it yet.
    Pending {
        /// Known working fallback.
        confirmed: Image,
        /// Verified staged descriptor.
        trial: Image,
    },
    /// The supervisor committed the attempt before giving control to the trial.
    Attempted {
        /// Known working fallback.
        confirmed: Image,
        /// Image that must pass startup checks and confirm its identity.
        trial: Image,
    },
}

impl BootState {
    pub(super) fn checked(self) -> Result<Self, Error> {
        let valid = match self {
            Self::Stable(image) => image.fits(),
            Self::Pending { confirmed, trial } | Self::Attempted { confirmed, trial } => {
                confirmed.fits() && trial.fits() && !overlaps(confirmed.area, trial.area)
            }
        };
        if valid { Ok(self) } else { Err(Error::Invalid) }
    }
}

/// Board-owned, power-loss-safe journal, provisioned with a known confirmed image.
/// Only this boot/update owner may advance it; changes must serialize with OTA.
/// On decode, reconstruct each grant against the board's actual reservations
/// and allowlist of bootable partitions. CRC alone does not authenticate metadata.
pub trait BootStore {
    /// Read the most recent complete journal entry. Report an unreadable or
    /// ambiguous journal as an error so the supervisor can enter recovery.
    ///
    /// # Errors
    /// Returns a persistent-media or invalid-record error.
    fn load(&mut self) -> Result<BootState, Error>;
    /// Compare against `expected`, write a peer record, commit last and verify
    /// before reporting success. After interruption, loads must yield either
    /// the old or the new record. Never destroy the sole committed record.
    ///
    /// # Errors
    /// Returns an error on a stale expectation or failed commit/readback.
    fn replace(&mut self, expected: BootState, next: BootState) -> Result<(), Error>;
}

/// Supervisor decision after verification and required durable journal changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootTarget {
    /// Boot the verified stable application.
    Confirmed(Image),
    /// Arm the board's reset watchdog before entering this single-attempt image.
    Trial(Image),
}

/// Choose an image for the board's boot supervisor. The callback must authenticate
/// the descriptor, enforce board/slot/vector compatibility and verify all image
/// bytes before handoff. The supervisor must arm its qualified reset watchdog
/// before jumping to a trial. A reboot after an unconfirmed attempt restores the
/// verified fallback. On any error enter board recovery or retry from reset.
///
/// # Errors
/// Rejects invalid images, conflicting entries or an incomplete journal commit.
pub fn select_boot(
    store: &mut impl BootStore,
    mut verify: impl FnMut(Image) -> Result<(), Error>,
) -> Result<BootTarget, Error> {
    let state = store.load()?.checked()?;
    match state {
        BootState::Stable(image) => {
            verify(image)?;
            Ok(BootTarget::Confirmed(image))
        }
        BootState::Pending { confirmed, trial } => {
            verify(confirmed)?;
            match verify(trial) {
                Ok(()) => {
                    store.replace(state, BootState::Attempted { confirmed, trial })?;
                    Ok(BootTarget::Trial(trial))
                }
                Err(Error::Invalid) => {
                    store.replace(state, BootState::Stable(confirmed))?;
                    Ok(BootTarget::Confirmed(confirmed))
                }
                // Leave the committed pending state intact on a transient read failure.
                Err(error) => Err(error),
            }
        }
        BootState::Attempted { confirmed, .. } => {
            verify(confirmed)?;
            store.replace(state, BootState::Stable(confirmed))?;
            Ok(BootTarget::Confirmed(confirmed))
        }
    }
}

/// Confirm only the image actually running after the board's startup self-tests.
/// Obtain the running slot and manifest independently of any transport request.
/// Disarm the trial watchdog only after the durable commit succeeds.
///
/// # Errors
/// Rejects an unattempted or mismatched trial, or an incomplete commit.
pub fn confirm_trial(store: &mut impl BootStore, running: Image) -> Result<(), Error> {
    let state = store.load()?.checked()?;
    match state {
        BootState::Attempted { trial, .. } if trial == running => {
            store.replace(state, BootState::Stable(trial))
        }
        // A retry after power loss or a lost commit acknowledgement is harmless.
        BootState::Stable(image) if image == running => Ok(()),
        _ => Err(Error::Invalid),
    }
}

/// Image policy, persistent storage, and measured worst-case work windows for a board.
pub trait BoardPolicy: BootStore {
    /// Board-qualified P25Q80 erase, program, and checkpoint timings.
    type Geometry: Geometry;
    /// Worst-case time for a full page readback, hash and vector validation.
    const SCAN_US: u32;
    /// Worst-case time for state lookup, compare-and-commit and verification.
    const JOURNAL_US: u32;
    /// Check the board's image format and vectors for the specified slot.
    /// Invoked before the first erase and again during final readback.
    ///
    /// # Errors
    /// Rejects incompatible headers, SP, reset entry, or image policy.
    fn first_page(&self, image: Image, page: &[u8; PAGE]) -> Result<(), Error>;
}

/// Staging policy for [`Receiver`]. Use an exclusively owned inactive-slot
/// `PartitionFlash` or an equivalent restricted board medium. The
/// boot store may live in independent nonvolatile memory. When sharing a NOR,
/// provide one serialized board adapter for all commands and partition grants.
/// Reinitialize after changing the running image. A device reset during download
/// keeps the confirmed entry; a new BEGIN starts the inactive image from scratch.
pub struct Staging<B> {
    board: B,
    running: Partition,
    inactive: Partition,
    before: Option<BootState>,
    scan: Option<ImageScan>,
}

impl<B: BoardPolicy> Staging<B> {
    /// Build a receiver policy for an independently identified running partition
    /// and one non-overlapping inactive grant.
    ///
    /// # Errors
    /// Rejects overlapping slots or geometry incompatible with the identified part.
    pub fn new(board: B, running: Partition, inactive: Partition) -> Result<Self, Error> {
        if overlaps(running, inactive)
            || B::Geometry::ERASE_BYTES != SECTOR as u32
            || B::Geometry::ERASED != 0xff
            || B::Geometry::CHECKPOINT_BYTES == 0
            || B::Geometry::ERASE_US == 0
            || B::Geometry::PROGRAM_US == 0
            || B::SCAN_US == 0
            || B::JOURNAL_US == 0
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            board,
            running,
            inactive,
            before: None,
            scan: None,
        })
    }

    fn candidate(&self, trusted: &[u8; 40]) -> Result<Image, Error> {
        let image = Image {
            area: self.inactive,
            manifest: *trusted,
        };
        if !image.fits() {
            return Err(Error::Invalid);
        }
        Ok(image)
    }
}

impl<M: Medium, B: BoardPolicy> Install<M, PAGE> for Staging<B> {
    type Geometry = B::Geometry;

    fn poll_begin(
        &mut self,
        _: &mut M,
        trusted: &[u8; 40],
        permit: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        self.scan = None;
        self.before = None;
        let image = self.candidate(trusted)?;
        if !permit(B::JOURNAL_US) {
            return Poll::Pending;
        }
        let state = self.board.load()?.checked()?;
        match state {
            BootState::Stable(current) if current.area == self.running => {
                self.before = Some(state);
                Poll::Ready(Ok(image.area.start))
            }
            _ => Poll::Ready(Err(Error::Pending)),
        }
    }

    fn first_page(&self, trusted: &[u8; 40], page: &[u8; PAGE]) -> Result<(), Error> {
        self.board.first_page(self.candidate(trusted)?, page)
    }

    fn poll_finish(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE])>,
        permit: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let candidate = self.candidate(trusted)?;
        let Some((length, page)) = transfer else {
            self.scan = None;
            if !permit(B::JOURNAL_US) {
                return Poll::Pending;
            }
            return Poll::Ready(match self.board.load()?.checked()? {
                BootState::Pending { confirmed, trial }
                | BootState::Attempted { confirmed, trial }
                    if confirmed.area == self.running && trial == candidate =>
                {
                    Ok(())
                }
                BootState::Stable(image) if image == candidate => Ok(()),
                _ => Err(Error::Invalid),
            });
        };
        if length != candidate.length() {
            return Poll::Ready(Err(Error::Invalid));
        }
        let before = self.before.ok_or(Error::Invalid)?;
        let BootState::Stable(confirmed) = before else {
            return Poll::Ready(Err(Error::Invalid));
        };
        let scan = self.scan.get_or_insert_with(ImageScan::new);
        if scan.offset() < length {
            if !permit(B::SCAN_US) {
                return Poll::Pending;
            }
            let first = scan.offset() == 0;
            let used = scan.read_page(medium, candidate.area.start, length, page)?;
            if first {
                self.board.first_page(candidate, page)?;
            }
            if page[used..].iter().any(|b| *b != 0xff) {
                return Poll::Ready(Err(Error::Invalid));
            }
            return Poll::Pending;
        }
        if !permit(B::JOURNAL_US) {
            return Poll::Pending;
        }
        let crc = scan.verify(&trusted[8..])?;
        if crc.to_le_bytes() != trusted[4..8] {
            return Poll::Ready(Err(Error::Invalid));
        }
        Poll::Ready(self.board.replace(
            before,
            BootState::Pending {
                confirmed,
                trial: candidate,
            },
        ))
    }

    fn cancel_verification(&mut self) {
        self.scan = None;
    }
}

#[cfg(target_arch = "arm")]
impl Medium for super::PartitionFlash<'_> {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.read(offset, bytes).map_err(map_error)
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.erase_sector(offset).map_err(map_error)
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.program(offset, bytes).map_err(map_error)
    }
}

#[cfg(target_arch = "arm")]
fn map_error(error: super::Error) -> Error {
    match error {
        super::Error::Bounds => Error::Invalid,
        _ => Error::Media,
    }
}
