//! Resumable OTA receiver for the ROM or A/B installation path. The GATT client never supplies a physical write address.
use crate::flash_layout::{APP, COPY_UNIT, STAGING, UpgradePlan};
use core::task::{Poll, ready};
use sha2::{Digest, Sha256};

/// SDK secondary boot-information sector.
pub const INFO: u32 = 0x1000;
/// Last word of the SDK OTA header, separate from its protected prefix.
pub const MARKER: u32 = INFO + 48;
/// SDK install magic (written last).
pub const MAGIC: u32 = 0x5152_5251;
const PAGE: u32 = 256;
const SECTOR: u32 = 4096;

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

use crate::ota_policy::crc_update;
pub use crate::ota_policy::manifest;
#[cfg(feature = "ota-ab")]
mod ab;
#[cfg(feature = "ota-ab")]
pub use ab::AbInstall;

#[derive(Debug)]
struct Transfer {
    start: u32,
    received: u32,
    page: [u8; PAGE as usize],
    suspended: bool,
}

/// Transfer state retained in RAM across BLE connections and an approved image digest.
pub struct Receiver<M, I = RomInstall> {
    medium: M,
    install: I,
    trusted: [u8; 40],
    transfer: Option<Transfer>,
}

impl<M, I> core::fmt::Debug for Receiver<M, I> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Receiver")
            .field("active", &self.transfer.is_some())
            .finish_non_exhaustive()
    }
}

impl<M: Medium> Receiver<M> {
    /// Create the receiver for an explicitly approved raw image.
    pub const fn new(medium: M, trusted: [u8; 40]) -> Self {
        Self {
            medium,
            install: RomInstall,
            trusted,
            transfer: None,
        }
    }
}

/// Storage policy used by the shared OTA frame receiver.
#[doc(hidden)]
pub trait Install<M> {
    /// Check the target and return its physical start for this download.
    fn poll_begin(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>>;

    /// Check that all flash writes caused by the DATA frame can finish.
    fn data_fits(
        &self,
        _received: u32,
        _end: u32,
        _size: u32,
        _permit_work: &mut impl FnMut(u32) -> bool,
    ) -> bool {
        true
    }

    /// Validate the first buffered page before its sector is erased.
    fn first_page(&self, _trusted: &[u8; 40], _page: &[u8; PAGE as usize]) -> Result<(), Error> {
        Ok(())
    }

    /// Verify the completed download and publish its install record.
    fn poll_finish(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>>;

    /// Discard progress from a verification that stopped being polled.
    fn cancel_verification(&mut self) {}
}

/// Installs through the ROM's layout-v1 staging and copy path.
#[derive(Debug)]
pub struct RomInstall;

impl<M: Medium, I: Install<M>> Receiver<M, I> {
    /// Discard uncommitted state.
    pub fn abort(&mut self) {
        self.install.cancel_verification();
        self.transfer = None;
    }

    /// Require a new BEGIN or RESUME before accepting data from a new connection.
    pub fn suspend(&mut self) {
        self.install.cancel_verification();
        if let Some(transfer) = &mut self.transfer {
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
    /// A/B flash step. A denied step returns `Pending` without performing that
    /// work. The caller must poll the same frame when a new window is available.
    /// The ROM installer handles writes synchronously and does not use the gate.
    pub fn poll_receive_with_budget(
        &mut self,
        frame: &[u8],
        mut permit_work: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        if let Some((&1, data)) = frame.split_first()
            && data == &self.trusted[..8]
            && !self.active()
        {
            let start = ready!(self.install.poll_begin(
                &mut self.medium,
                &self.trusted,
                &mut permit_work
            ))?;
            self.transfer = Some(Transfer {
                start,
                received: 0,
                page: [0xff; PAGE as usize],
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
                let count = u32::try_from(payload.len()).map_err(|_| Error::Invalid)?;
                if word(data) != t.received || count > size - t.received {
                    return Poll::Ready(Err(Error::Invalid));
                }
                if !self
                    .install
                    .data_fits(t.received, t.received + count, size, permit_work)
                {
                    return Poll::Pending;
                }
                for &byte in payload {
                    t.page[(t.received % PAGE) as usize] = byte;
                    t.received += 1;
                    if t.received.is_multiple_of(PAGE) || t.received == size {
                        let address = t.start + (t.received - 1) / PAGE * PAGE;
                        if address == t.start {
                            self.install.first_page(&self.trusted, &t.page)?;
                        }
                        if address.is_multiple_of(SECTOR) {
                            self.medium.erase(address)?;
                        }
                        self.medium.program(address, &t.page)?;
                        t.page.fill(0xff);
                    }
                }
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
            || !offset.is_multiple_of(SECTOR)
            || offset > t.received
        {
            return Err(Error::Invalid);
        }
        // Re-erase the resumed sector on its first page. Completed
        // earlier sectors stay in place even when an ATT response was lost.
        t.received = offset;
        t.page.fill(0xff);
        t.suspended = false;
        Ok(())
    }
}

impl<M: Medium> Install<M> for RomInstall {
    fn poll_begin(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        _permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        let size = word(trusted);
        if size < 36
            || UpgradePlan::check(size, size as usize, STAGING.start, APP.start, COPY_UNIT)
                .is_none()
        {
            return Poll::Ready(Err(Error::Invalid));
        }
        let mut marker = [0; 4];
        medium.read(MARKER, &mut marker)?;
        if word(&marker) == MAGIC {
            return Poll::Ready(Err(Error::Pending));
        }
        Poll::Ready(Ok(STAGING.start))
    }

    fn poll_finish(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
        _permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        Poll::Ready(match transfer {
            Some((received, page)) => finish_rom(medium, trusted, received, page),
            None => Err(Error::Invalid),
        })
    }
}

#[inline(never)]
fn finish_rom(
    medium: &mut impl Medium,
    trusted: &[u8; 40],
    received: u32,
    page: &mut [u8; PAGE as usize],
) -> Result<(), Error> {
    let size = word(trusted);
    let expected_crc = word(&trusted[4..]);
    let plan = UpgradePlan::check(size, received as usize, STAGING.start, APP.start, COPY_UNIT)
        .ok_or(Error::Invalid)?;
    for address in
        (STAGING.start + size.next_multiple_of(SECTOR)..plan.staging().end).step_by(SECTOR as usize)
    {
        medium.erase(address)?;
    }
    let mut hash = Sha256::new();
    let mut crc = u32::MAX;
    let mut version = 0;
    for address in plan.staging().step_by(PAGE as usize) {
        let offset = (address - STAGING.start) as usize;
        let len = (size as usize).saturating_sub(offset).min(PAGE as usize);
        medium.read(address, page)?;
        if offset == 0 {
            let sp = word(page);
            let pc = word(&page[4..]);
            if !sp.is_multiple_of(8)
                || !(0x2000_0008..=0x2001_8000).contains(&sp)
                || pc & 1 == 0
                || !(0x1000_2000..0x1000_2000 + size).contains(&(pc & !1))
            {
                return Err(Error::Invalid);
            }
            version = word(&page[32..]);
        }
        hash.update(&page[..len]);
        crc = crc_update(crc, &page[..len]);
        if page[len..].iter().any(|&b| b != 0xff) {
            return Err(Error::Media);
        }
    }
    if !crc != expected_crc || hash.finalize()[..] != trusted[8..] {
        return Err(Error::Invalid);
    }
    // SDK v0.3.6 examples/common/ota/ota.h: 12 words preceding ota_magic.
    let mut prefix = [0u8; 48];
    for (out, value) in prefix.chunks_exact_mut(4).zip([
        version,
        STAGING.start,
        size,
        APP.start,
        COPY_UNIT,
        8,
        expected_crc,
        MAGIC,
        0,
        0x00d0_2e83,
        0,
    ]) {
        out.copy_from_slice(&value.to_le_bytes());
    }
    let info_crc = !crc_update(u32::MAX, &prefix[..44]);
    prefix[44..].copy_from_slice(&info_crc.to_le_bytes());
    medium.erase(INFO)?;
    medium.program(INFO, &prefix)?;
    let mut actual = [0; 52];
    medium.read(INFO, &mut actual)?;
    if actual[..48] != prefix || word(&actual[48..]) != u32::MAX {
        return Err(Error::Media);
    }
    // The matching prefix retains exactly the source, destination and
    // lengths already validated by the checked copy plan above.
    medium.program(MARKER, &MAGIC.to_le_bytes())?;
    medium.read(MARKER, &mut actual[..4])?;
    if word(&actual) != MAGIC {
        return Err(Error::Media);
    }
    Ok(())
}
