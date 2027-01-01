//! Allocation-free BEGIN/DATA/FINISH/RESUME receiver for a pinned firmware image.
//! The transport must authorize every write/poll and suspend the receiver on link loss.
//! The board owns its medium, validates both the physical target and boot policy,
//! and publishes only the verified image; a FINISH without a transfer is a read-only replay.
#![no_std]
use core::task::{Poll, ready};
#[cfg(feature = "maintenance-status")]
mod maintenance;
#[cfg(feature = "maintenance-status")]
pub use maintenance::MaintenanceStatus;
#[cfg(feature = "sha256")]
mod scan;
#[cfg(feature = "sha256")]
pub use scan::{ImageScan, manifest};
mod crc;
#[cfg(feature = "durable")]
pub mod durable;
pub mod journal;
#[cfg(feature = "release-auth")]
pub mod release;
pub use crc::crc_update;

/// Receiver rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Malformed frame, incompatible image, wrong sequence or incomplete download.
    Invalid,
    /// Storage or readback failed.
    Media,
    /// There is already a published install.
    Pending,
}

/// Exclusive board adapter. Returning success means the operation has completed.
/// Report failed storage accesses or ambiguous completion as [`Error::Media`].
pub trait Medium {
    /// Read bytes from an allowed mapped range.
    ///
    /// # Errors
    /// Rejects invalid spans and reports controller or media failures.
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error>;
    /// Erase one aligned sector.
    ///
    /// # Errors
    /// Rejects invalid spans and reports controller or media failures.
    fn erase(&mut self, offset: u32) -> Result<(), Error>;
    /// Program within one page without erasing it.
    ///
    /// # Errors
    /// Rejects invalid spans and reports controller or media failures.
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error>;
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[derive(Debug)]
struct Transfer<const PAGE: usize> {
    start: u32,
    received: u32,
    page: [u8; PAGE],
    suspended: bool,
}

/// Transfer state retained in RAM across connections.
/// `RETRY` is the largest DATA payload that can be split across polls (15 bytes
/// fits the default ATT MTU). Set it to the link's negotiated maximum on a board
/// that needs single-page windows. Zero selects whole-frame admission for links
/// whose maximum write fits the adapter's worst-case window.
pub struct Receiver<M, I, const PAGE: usize, const RETRY: usize = 15> {
    medium: M,
    install: I,
    trusted: [u8; 40],
    transfer: Option<Transfer<PAGE>>,
    partial: Option<PartialWrite<RETRY>>,
    #[cfg(feature = "maintenance-status")]
    maintenance_work: maintenance::Work,
}

struct PartialWrite<const RETRY: usize> {
    start: u32,
    len: usize,
    payload: [u8; RETRY],
}

impl<M, I, const PAGE: usize, const RETRY: usize> core::fmt::Debug for Receiver<M, I, PAGE, RETRY> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Receiver")
            .field("active", &self.transfer.is_some())
            .finish_non_exhaustive()
    }
}

/// NOR geometry, transport checkpoint interval and time estimates supplied by the adapter.
pub trait Geometry {
    /// Physical erase unit, in bytes. Must be a nonzero multiple of the page size.
    const ERASE_BYTES: u32;
    /// Checkpoint interval specified by the wire protocol, independently of erase size.
    const CHECKPOINT_BYTES: u32;
    /// Worst-case time, in microseconds, to erase one unit.
    const ERASE_US: u32;
    /// Worst-case time, in microseconds, to program one page.
    const PROGRAM_US: u32;
    /// Value of erased bytes used for final page padding.
    const ERASED: u8 = 0xff;
}
/// Storage policy used by the shared OTA frame receiver.
pub trait Install<M, const PAGE: usize> {
    /// Storage and wire geometry for this target.
    type Geometry: Geometry;

    /// Check the target and return its physical start for this download.
    fn poll_begin(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>>;

    /// Validate the first buffered page before its sector is erased.
    ///
    /// # Errors
    /// Returns an error if the candidate is incompatible with the target.
    fn first_page(&self, _trusted: &[u8; 40], _page: &[u8; PAGE]) -> Result<(), Error> {
        Ok(())
    }

    /// Verify the completed download and publish its install record. When `transfer`
    /// is absent, accept only an already-published matching image, using reads alone.
    /// Return `Pending` to yield and retain progress. A policy keeps its BEGIN and
    /// FINISH cursors distinct and discards stale progress when switching commands.
    fn poll_finish(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE])>,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>>;

    /// Discard progress from a verification that stopped being polled.
    fn cancel_verification(&mut self) {}

    /// Retain a newly verified proof for durable install metadata, if needed.
    ///
    /// The release receiver calls this once when binding that release, after
    /// applying the board's signature policy and checking for an owned transfer.
    #[cfg(feature = "release-auth")]
    fn bind_release(&mut self, _release: release::ReleaseManifest, _proof: &release::Envelope) {}
}

impl<M: Medium, I: Install<M, PAGE>, const PAGE: usize, const RETRY: usize>
    Receiver<M, I, PAGE, RETRY>
{
    // with_policy validates this constant at instantiation.
    #[allow(clippy::cast_possible_truncation)]
    const PAGE_BYTES: u32 = PAGE as u32;

    /// Construct a receiver pinned to the little-endian length, CRC-32 and digest
    /// of one approved image. Only its length and CRC are supplied on the wire.
    pub const fn with_policy(medium: M, install: I, trusted: [u8; 40]) -> Self {
        const {
            assert!(PAGE > 0 && PAGE <= u32::MAX as usize);
            assert!(
                I::Geometry::ERASE_BYTES > 0
                    && I::Geometry::ERASE_BYTES.is_multiple_of(Self::PAGE_BYTES)
            );
            assert!(I::Geometry::CHECKPOINT_BYTES > 0);
        }
        Self {
            medium,
            install,
            trusted,
            transfer: None,
            partial: None,
            #[cfg(feature = "maintenance-status")]
            maintenance_work: maintenance::Work::Idle,
        }
    }

    /// Report the receiver's observed work and publication state in RAM.
    ///
    /// To leave maintenance, separately drain pending ATT replies, stop admitting
    /// writes and verify the board's medium and durable install state. In
    /// particular, a new receiver does not inspect an existing install record.
    #[cfg(feature = "maintenance-status")]
    #[must_use]
    pub fn maintenance_status(&self) -> MaintenanceStatus {
        self.maintenance_work
            .status(self.transfer.as_ref().map(|transfer| transfer.suspended))
    }

    fn cancel_work(&mut self) {
        self.install.cancel_verification();
        #[cfg(feature = "maintenance-status")]
        self.maintenance_work.cancel_step();
    }

    /// Discard uncommitted state.
    pub fn abort(&mut self) {
        self.cancel_work();
        self.transfer = None;
        self.partial = None;
    }

    /// Require a new BEGIN or RESUME before accepting data from a new connection.
    pub fn suspend(&mut self) {
        self.cancel_work();
        if let Some(transfer) = &mut self.transfer {
            if let Some(partial) = self.partial.take() {
                // The peer has received no acknowledgement for this frame.
                transfer.received = partial.start;
            }
            transfer.suspended = true;
        }
    }

    fn active(&self) -> bool {
        self.transfer.as_ref().is_some_and(|t| !t.suspended)
    }

    /// Handle one ATT Write Request. All multibyte fields are little endian.
    /// BEGIN(1,length,crc32), DATA(2,offset,bytes), FINISH(3),
    /// RESUME(4,length,crc32,offset).
    ///
    /// # Errors
    /// An active transfer is abandoned on error. A rejected connection or
    /// resume frame leaves a suspended transfer available for a retry.
    pub fn receive(&mut self, frame: &[u8]) -> Result<(), Error> {
        loop {
            if let Poll::Ready(result) = self.poll_receive(frame) {
                return result;
            }
        }
    }

    /// Process a write in bounded steps, retaining its verification cursor.
    /// Poll with the same frame until it completes. A different frame or
    /// suspension cancels a partially verified BEGIN or FINISH.
    pub fn poll_receive(&mut self, frame: &[u8]) -> Poll<Result<(), Error>> {
        self.poll_receive_with_budget(frame, |_| true)
    }

    /// Process a write, asking for the time in microseconds required by each
    /// DATA flush and each FINISH step. A denied step returns `Pending` before
    /// performing the work. Poll the same frame in the next window.
    pub fn poll_receive_with_budget(
        &mut self,
        frame: &[u8],
        permit_work: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let result = self.poll_step(frame, permit_work);
        #[cfg(feature = "maintenance-status")]
        self.maintenance_work.observe(frame, result);
        result
    }

    fn poll_step(
        &mut self,
        frame: &[u8],
        mut permit_work: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        if RETRY != 0
            && let Some(partial) = &self.partial
            && !matches!(frame, [2, a, b, c, d, tail @ ..] if
                u32::from_le_bytes([*a, *b, *c, *d]) == partial.start
                    && tail == &partial.payload[..partial.len])
        {
            self.abort();
            return Poll::Ready(Err(Error::Invalid));
        }
        if let Some((&1, data)) = frame.split_first()
            && data == &self.trusted[..8]
            && !self.active()
        {
            let start = ready!(self.install.poll_begin(
                &mut self.medium,
                &self.trusted,
                &mut permit_work
            ))?;
            // A complete final page must fit in the address space, including
            // its erased padding. Never permit a misaligned starting erase.
            let size = word(&self.trusted);
            if size == 0
                || !start.is_multiple_of(I::Geometry::ERASE_BYTES)
                || size
                    .checked_next_multiple_of(Self::PAGE_BYTES)
                    .and_then(|n| start.checked_add(n))
                    .is_none()
            {
                return Poll::Ready(Err(Error::Invalid));
            }
            self.transfer = Some(Transfer {
                start,
                received: 0,
                page: [I::Geometry::ERASED; PAGE],
                suspended: false,
            });
            return Poll::Ready(Ok(()));
        }
        if frame == [3] {
            let transfer = self
                .transfer
                .as_mut()
                .filter(|t| !t.suspended)
                .map(|t| (t.received, &mut t.page));
            if let Some((received, _)) = &transfer
                && *received != word(&self.trusted)
            {
                self.abort();
                return Poll::Ready(Err(Error::Invalid));
            }
            let had_transfer = transfer.is_some();
            let result = self.install.poll_finish(
                &mut self.medium,
                &self.trusted,
                transfer,
                &mut permit_work,
            );
            if result.is_ready() && had_transfer {
                self.abort();
            }
            return result;
        }
        self.install.cancel_verification();
        let result = self.dispatch(frame, &mut permit_work);
        if matches!(result, Poll::Ready(Err(_))) && self.active() {
            self.abort();
        }
        result
    }

    fn dispatch(
        &mut self,
        frame: &[u8],
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        Poll::Ready(match frame.split_first() {
            Some((&2, data)) if data.len() > 4 && self.active() => {
                let t = self.transfer.as_mut().ok_or(Error::Invalid)?;
                let payload = &data[4..];
                let size = word(&self.trusted);
                let start = word(data);
                let count = u32::try_from(payload.len()).map_err(|_| Error::Invalid)?;
                let end = start
                    .checked_add(count)
                    .filter(|&n| n <= size)
                    .ok_or(Error::Invalid)?;
                let continuing = RETRY != 0 && self.partial.is_some();
                if !continuing && start != t.received {
                    return Poll::Ready(Err(Error::Invalid));
                }
                let remaining = &payload[(t.received - start) as usize..];
                let available = Self::PAGE_BYTES - (t.received % Self::PAGE_BYTES);
                let split = RETRY != 0 && payload.len() <= RETRY && end - t.received > available;
                let chunk = if split {
                    &remaining[..available as usize]
                } else {
                    remaining
                };
                let frame_end = end;
                let end = if split { t.received + available } else { end };
                let before = t.received / Self::PAGE_BYTES;
                let after = if end == size {
                    end.div_ceil(Self::PAGE_BYTES)
                } else {
                    end / Self::PAGE_BYTES
                };
                let pages = after - before;
                let pages_per_erase = I::Geometry::ERASE_BYTES / Self::PAGE_BYTES;
                let erases = after.div_ceil(pages_per_erase) - before.div_ceil(pages_per_erase);
                if pages != 0 {
                    let budget = pages
                        .checked_mul(I::Geometry::PROGRAM_US)
                        .and_then(|t| erases.checked_mul(I::Geometry::ERASE_US)?.checked_add(t))
                        .ok_or(Error::Invalid)?;
                    if !permit_work(budget) {
                        if RETRY != 0 && pages > 1 && payload.len() > RETRY {
                            // This frame exceeds the advertised split-write limit;
                            // repeated identical narrow windows cannot advance it.
                            return Poll::Ready(Err(Error::Invalid));
                        }
                        return Poll::Pending;
                    }
                }
                for &byte in chunk {
                    t.page[(t.received % Self::PAGE_BYTES) as usize] = byte;
                    t.received += 1;
                    if t.received.is_multiple_of(Self::PAGE_BYTES) || t.received == size {
                        let address =
                            t.start + (t.received - 1) / Self::PAGE_BYTES * Self::PAGE_BYTES;
                        if address == t.start {
                            self.install.first_page(&self.trusted, &t.page)?;
                        }
                        if address.is_multiple_of(I::Geometry::ERASE_BYTES) {
                            self.medium.erase(address)?;
                        }
                        self.medium.program(address, &t.page)?;
                        t.page.fill(I::Geometry::ERASED);
                    }
                }
                if split {
                    if !continuing {
                        let mut partial = PartialWrite {
                            start,
                            len: payload.len(),
                            payload: [0; RETRY],
                        };
                        partial.payload[..payload.len()].copy_from_slice(payload);
                        self.partial = Some(partial);
                    }
                    return Poll::Pending;
                }
                debug_assert_eq!(t.received, frame_end);
                self.partial = None;
                Ok(())
            }
            Some((&4, data)) => self.resume(data),
            _ => Err(Error::Invalid),
        })
    }

    #[inline(never)]
    fn resume(&mut self, data: &[u8]) -> Result<(), Error> {
        let (manifest, offset) = data.split_at_checked(8).ok_or(Error::Invalid)?;
        let offset = u32::from_le_bytes(offset.try_into().map_err(|_| Error::Invalid)?);
        let t = self.transfer.as_mut().ok_or(Error::Invalid)?;
        if manifest != &self.trusted[..8]
            || !t.suspended
            || !offset.is_multiple_of(I::Geometry::CHECKPOINT_BYTES)
            || !offset.is_multiple_of(I::Geometry::ERASE_BYTES)
            || offset > t.received
        {
            return Err(Error::Invalid);
        }
        // Re-erase the resumed sector on its first page. Completed
        // earlier sectors stay in place even when an ATT response was lost.
        t.received = offset;
        t.page.fill(I::Geometry::ERASED);
        t.suspended = false;
        Ok(())
    }
}
