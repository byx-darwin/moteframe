//! Resumable OTA receiver for the ROM or A/B installation path. The GATT client never supplies a physical write address.
use crate::flash_layout::{APP, COPY_UNIT, STAGING, UpgradePlan};
use core::task::Poll;
pub use moteframe_ota::{Error, Medium};
use moteframe_ota::{Geometry, ImageScan, Install};

/// SDK secondary boot-information sector.
pub const INFO: u32 = 0x1000;
/// Last word of the SDK OTA header, separate from its protected prefix.
pub const MARKER: u32 = INFO + 48;
/// SDK install magic (written last).
pub const MAGIC: u32 = 0x5152_5251;
const PAGE: u32 = 256;
const SECTOR: u32 = 4096;
// Puya P25Q80U Table 5-4: 20 ms maximum for one sector erase and 3 ms
// for one page program. Allow time for the commands and protection changes.
const ERASE_US: u32 = 23_000;
const PROGRAM_US: u32 = 5_000;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

use crate::ota_policy::crc_update;
pub use crate::ota_policy::manifest;
#[cfg(feature = "ota-ab")]
mod ab;
#[cfg(feature = "ota-ab")]
pub use ab::AbInstall;
#[cfg(feature = "ota-release-auth")]
pub use ab::SignedAbReceiver;

/// FR8029D NOR timing and the wearable protocol's 4 KiB reconnect checkpoint.
#[derive(Debug)]
pub struct FrNor;
impl Geometry for FrNor {
    const ERASE_BYTES: u32 = SECTOR;
    const CHECKPOINT_BYTES: u32 = 4096;
    const ERASE_US: u32 = ERASE_US;
    const PROGRAM_US: u32 = PROGRAM_US;
}

type CoreReceiver<M, I> = moteframe_ota::Receiver<M, I, { PAGE as usize }, 0>;

/// FR8029D receiver with a ROM or slot installer.
#[derive(Debug)]
pub struct Receiver<M, I = RomInstall>(CoreReceiver<M, I>);

impl<M, I> core::ops::Deref for Receiver<M, I> {
    type Target = CoreReceiver<M, I>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<M, I> core::ops::DerefMut for Receiver<M, I> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl<M: Medium> Receiver<M> {
    /// Create a ROM receiver for an explicitly approved raw image.
    pub const fn new(medium: M, trusted: [u8; 40]) -> Self {
        Self(CoreReceiver::with_policy(
            medium,
            RomInstall { scan: None },
            trusted,
        ))
    }
}

/// Installs through the ROM's layout-v1 staging and copy path.
#[derive(Debug)]
pub struct RomInstall {
    scan: Option<RomScan>,
}

#[derive(Debug)]
struct RomScan {
    image: ImageScan,
    version: u32,
    phase: RomPhase,
}

#[derive(Debug)]
enum RomPhase {
    Verify,
    EraseInfo,
    Header,
    Marker,
}

// One 256-byte page read plus SHA-256/CRC, or a short header readback.
const VERIFY_US: u32 = 6_000;

#[cfg(feature = "wearable-product-ota")]
impl<M: Medium, I: Install<M, { PAGE as usize }>> Receiver<M, I> {
    /// Product-facing OTA ingress. Check the live App identity and privilege on every
    /// poll, including a replayed FINISH, before accessing the NOR receiver.
    /// Drop the connection's pending write and call suspend on link loss.
    pub fn poll_product_write(
        &mut self,
        endpoint: &moteframe_wearable_protocol::endpoint::Endpoint,
        product: &impl moteframe_wearable_protocol::endpoint::Product,
        value: &[u8],
        permit_work: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        if endpoint.ota(product, value).is_err() {
            return Poll::Ready(Err(Error::Invalid));
        }
        self.poll_receive_with_budget(value, permit_work)
    }
}
impl<M: Medium> Install<M, { PAGE as usize }> for RomInstall {
    type Geometry = FrNor;
    fn poll_begin(
        &mut self,
        medium: &mut M,
        trusted: &[u8; 40],
        _permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        self.scan = None;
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

impl RomInstall {
    #[expect(
        clippy::too_many_lines,
        reason = "keep the ordered ROM publication phases and their budgets in one exhaustive match"
    )]
    #[inline(never)]
    fn finish_step(
        &mut self,
        medium: &mut impl Medium,
        trusted: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE as usize])>,
        permit_work: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let size = word(trusted);
        let publishing = transfer.is_some();
        let mut replay_page;
        let (received, page) = if let Some(transfer) = transfer {
            transfer
        } else {
            replay_page = [0; PAGE as usize];
            (size, &mut replay_page)
        };
        let plan = UpgradePlan::check(size, received as usize, STAGING.start, APP.start, COPY_UNIT)
            .filter(|_| size >= 36)
            .ok_or(Error::Invalid)?;
        let end = plan.staging().end - STAGING.start;
        if self.scan.is_none() {
            // A copy unit spans two sectors, so at most one untouched sector
            // needs erasing beyond the final DATA sector. Never erase on replay.
            let padding = size.next_multiple_of(SECTOR);
            if !publishing {
                if !permit_work(VERIFY_US) {
                    return Poll::Pending;
                }
                medium.read(MARKER, &mut page[..4])?;
                if word(page) != MAGIC {
                    return Poll::Ready(Err(Error::Invalid));
                }
            } else if padding < end {
                if !permit_work(ERASE_US) {
                    return Poll::Pending;
                }
                medium.erase(STAGING.start + padding)?;
            }
            self.scan = Some(RomScan {
                image: ImageScan::new(),
                version: 0,
                phase: RomPhase::Verify,
            });
            if !publishing || padding < end {
                return Poll::Pending;
            }
        }
        let scan = self.scan.as_mut().ok_or(Error::Invalid)?;
        match scan.phase {
            RomPhase::Verify => {
                if !permit_work(VERIFY_US) {
                    return Poll::Pending;
                }
                let first = scan.image.offset() == 0;
                let count = scan.image.read_page(medium, STAGING.start, size, page)?;
                if first {
                    let sp = word(page);
                    let pc = word(&page[4..]);
                    if !sp.is_multiple_of(8)
                        || !(0x2000_0008..=0x2001_8000).contains(&sp)
                        || pc & 1 == 0
                        || !(0x1000_2000..0x1000_2000 + size).contains(&(pc & !1))
                    {
                        return Poll::Ready(Err(Error::Invalid));
                    }
                    scan.version = word(&page[32..]);
                }
                if page[count..].iter().any(|&b| b != 0xff) {
                    return Poll::Ready(Err(Error::Media));
                }
                if scan.image.offset() == end {
                    if scan.image.verify(&trusted[8..])? != word(&trusted[4..]) {
                        return Poll::Ready(Err(Error::Invalid));
                    }
                    scan.phase = if publishing {
                        RomPhase::EraseInfo
                    } else {
                        RomPhase::Header
                    };
                }
            }
            RomPhase::EraseInfo => {
                if !permit_work(ERASE_US) {
                    return Poll::Pending;
                }
                medium.erase(INFO)?;
                scan.phase = RomPhase::Header;
            }
            RomPhase::Header => {
                let budget = if publishing {
                    PROGRAM_US + VERIFY_US
                } else {
                    VERIFY_US
                };
                if !permit_work(budget) {
                    return Poll::Pending;
                }
                let prefix = rom_prefix(scan.version, size, word(&trusted[4..]));
                if publishing {
                    medium.program(INFO, &prefix)?;
                }
                medium.read(INFO, &mut page[..52])?;
                let marker = if publishing { u32::MAX } else { MAGIC };
                if page[..48] != prefix || word(&page[48..]) != marker {
                    return Poll::Ready(Err(Error::Media));
                }
                if !publishing {
                    return Poll::Ready(Ok(()));
                }
                scan.phase = RomPhase::Marker;
            }
            RomPhase::Marker => {
                if !permit_work(PROGRAM_US + VERIFY_US) {
                    return Poll::Pending;
                }
                medium.program(MARKER, &MAGIC.to_le_bytes())?;
                medium.read(MARKER, &mut page[..4])?;
                return Poll::Ready(if word(page) == MAGIC {
                    Ok(())
                } else {
                    Err(Error::Media)
                });
            }
        }
        Poll::Pending
    }
}

fn rom_prefix(version: u32, size: u32, expected_crc: u32) -> [u8; 48] {
    // SDK v0.3.6 examples/common/ota/ota.h: 12 words preceding ota_magic.
    let mut prefix = [0u8; 48];
    let (words, _) = prefix.as_chunks_mut::<4>();
    for (out, value) in words.iter_mut().zip([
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
        *out = value.to_le_bytes();
    }
    let info_crc = !crc_update(u32::MAX, &prefix[..44]);
    prefix[44..].copy_from_slice(&info_crc.to_le_bytes());
    prefix
}
