//! Board-selected NOR map, separately provisioned approval record and runtime selection.
use core::ops::Range;
use fr8026d_chip::qspi::{
    Partition,
    ota::{BootMap, BootState, Error, Image},
};
use moteframe_ota::crc_update;

include!(concat!(env!("OUT_DIR"), "/product_map.rs"));

/// Versioned approval record: eight-byte header, two pinned manifests, then CRC-32.
pub const RECORD_BYTES: usize = 92;
const HEADER: &[u8; 8] = b"MF26PIN\x01";
const XIP: u32 = 0x1000_0000;

/// The two approved descriptors decoded against the compile-time board map.
#[derive(Clone, Copy, Debug)]
pub struct Approvals(pub [Image; 2]);

/// Board-qualified partitions. Hardware access is possible only through the
/// private board adapter which grants writes to inactive image and journals.
pub fn slots() -> Result<[Partition; 2], Error> {
    Ok([
        partition(SLOT_RANGES[0].clone())?,
        partition(SLOT_RANGES[1].clone())?,
    ])
}
/// The two independently erasable journal sectors.
pub fn sectors() -> Result<[Partition; 2], Error> {
    Ok([
        partition(JOURNAL_RANGES[0].clone())?,
        partition(JOURNAL_RANGES[1].clone())?,
    ])
}
fn partition(range: Range<u32>) -> Result<Partition, Error> {
    Partition::new(range, RESERVED).map_err(|_| Error::Invalid)
}
/// Checked MCU address policy. Each vector check further restricts the target to its own slot.
pub fn boot_map() -> Result<BootMap, Error> {
    let start = SLOT_RANGES
        .iter()
        .map(|r| r.start)
        .min()
        .ok_or(Error::Invalid)?;
    let end = SLOT_RANGES
        .iter()
        .map(|r| r.end)
        .max()
        .ok_or(Error::Invalid)?;
    BootMap::new(XIP + start..XIP + end, APP_STACK)
}

impl Approvals {
    /// Check the format and CRC of the independently protected factory record.
    /// The board's authenticated provisioning and hardware ownership establish trust.
    pub fn decode(record: &[u8; RECORD_BYTES]) -> Result<Self, Error> {
        if &record[..8] != HEADER
            || (!crc_update(u32::MAX, &record[..88])).to_le_bytes() != record[88..]
        {
            return Err(Error::Invalid);
        }
        let areas = slots()?;
        let image = |area: Partition, bytes: &[u8]| {
            let manifest: [u8; 40] = bytes.try_into().map_err(|_| Error::Invalid)?;
            let size = u32::from_le_bytes(manifest[..4].try_into().map_err(|_| Error::Invalid)?);
            if size < 270 || size > area.range().end - area.range().start {
                return Err(Error::Invalid);
            }
            Ok(Image { area, manifest })
        };
        Ok(Self([
            image(areas[0], &record[8..48])?,
            image(areas[1], &record[48..88])?,
        ]))
    }
    /// Encode the two length/CRC/SHA-256 descriptors for factory provisioning.
    pub fn encode(manifests: [[u8; 40]; 2]) -> [u8; RECORD_BYTES] {
        let mut out = [0; RECORD_BYTES];
        out[..8].copy_from_slice(HEADER);
        out[8..48].copy_from_slice(&manifests[0]);
        out[48..88].copy_from_slice(&manifests[1]);
        let crc = (!crc_update(u32::MAX, &out[..88])).to_le_bytes();
        out[88..].copy_from_slice(&crc);
        out
    }
    fn index(self, image: Image) -> Result<usize, Error> {
        self.0
            .iter()
            .position(|i| *i == image)
            .ok_or(Error::Invalid)
    }

    /// Determine which complete application must survive the next download.
    /// An independent maintenance VTOR may only service an already stable journal.
    pub fn running(self, vtor: u32, state: BootState) -> Result<(usize, bool), Error> {
        match state {
            BootState::Stable(image) => {
                let idx = self.index(image)?;
                if vtor == XIP + MAINTENANCE.start || vtor == XIP + image.area.range().start {
                    Ok((idx, false))
                } else {
                    Err(Error::Invalid)
                }
            }
            BootState::Attempted { confirmed, trial } => {
                let ci = self.index(confirmed)?;
                let ti = self.index(trial)?;
                if ci != ti && vtor == XIP + trial.area.range().start {
                    Ok((ti, true))
                } else {
                    Err(Error::Pending)
                }
            }
            BootState::Pending { .. } => Err(Error::Pending),
        }
    }
}

#[cfg(target_arch = "arm")]
pub mod hardware;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_maintenance_requires_durable_approved_fallback_and_never_confirms_a_trial() {
        let mut manifests = [[0x12; 40], [0x24; 40]];
        for item in &mut manifests {
            item[..4].copy_from_slice(&300u32.to_le_bytes());
        }
        let mut record = Approvals::encode(manifests);
        let approved = Approvals::decode(&record).unwrap();
        let [a, b] = approved.0;
        assert_eq!(
            approved.running(XIP + MAINTENANCE.start, BootState::Stable(a)),
            Ok((0, false))
        );
        assert_eq!(
            approved.running(XIP + MAINTENANCE.start, BootState::Stable(b)),
            Ok((1, false))
        );
        assert_eq!(
            approved.running(XIP + a.area.range().start, BootState::Stable(b)),
            Err(Error::Invalid)
        );
        let state = BootState::Attempted {
            confirmed: a,
            trial: b,
        };
        assert_eq!(
            approved.running(XIP + MAINTENANCE.start, state),
            Err(Error::Pending)
        );
        assert_eq!(
            approved.running(XIP + b.area.range().start, state),
            Ok((1, true))
        );
        let mut wrong = a;
        wrong.manifest[12] ^= 1;
        assert_eq!(
            approved.running(XIP + MAINTENANCE.start, BootState::Stable(wrong)),
            Err(Error::Invalid)
        );
        record[50] ^= 1;
        assert!(Approvals::decode(&record).is_err());
    }
}
