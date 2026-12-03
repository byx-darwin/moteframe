//! Optional group-04 peripheral surface-temperature observation.
use super::{HistoryKind, HistoryRecord};
use crate::Status;
use core::fmt;

/// Context positively established at the point of acquisition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Context {
    /// Confirmed worn off the charger.
    Worn = 1,
    /// A confirmed active charging or precharging cycle.
    Charging = 2,
}
/// Qualified reading. The authenticated peer supplies the device portion of its origin.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    /// Trusted UTC seconds at acquisition. Zero denotes unavailable and cannot be encoded.
    pub utc: u32,
    /// Signed sensor temperature in 1/16 Celsius degrees.
    pub sixteenths_c: i16,
    /// Confirmed acquisition context.
    pub context: Context,
    /// Storage generation of the source acquisition.
    pub generation: u32,
    /// Acquisition owner's binding generation.
    pub binding: u32,
    /// Nonzero recording identity in this source generation and binding.
    pub recording: u32,
}
impl fmt::Debug for Observation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Observation").finish_non_exhaustive()
    }
}
impl Observation {
    /// Build one complete immutable group-04 record with its independent history number.
    /// # Errors
    /// Rejects unavailable time or an invalid history or acquisition number.
    pub fn record(self, id: u32) -> Result<HistoryRecord, Status> {
        let mut b = [0; 19];
        b[..4].copy_from_slice(&self.utc.to_le_bytes());
        b[4..6].copy_from_slice(&self.sixteenths_c.to_le_bytes());
        b[6] = self.context as u8;
        b[7..11].copy_from_slice(&self.generation.to_le_bytes());
        b[11..15].copy_from_slice(&self.binding.to_le_bytes());
        b[15..19].copy_from_slice(&self.recording.to_le_bytes());
        HistoryRecord::new(id, HistoryKind::SkinTemperature, &b)
    }
    /// Decode one complete validated payload from a group-04 record.
    /// # Errors
    /// Rejects missing UTC, unknown context, zero recording number, or wrong length.
    pub fn parse(content: &[u8]) -> Result<Self, Status> {
        let b: &[u8; 19] = content.try_into().map_err(|_| Status::Format)?;
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let utc = u32_at(0);
        let recording = u32_at(15);
        if utc == 0 || recording == 0 {
            return Err(Status::Format);
        }
        Ok(Self {
            utc,
            sixteenths_c: i16::from_le_bytes([b[4], b[5]]),
            context: match b[6] {
                1 => Context::Worn,
                2 => Context::Charging,
                _ => return Err(Status::Format),
            },
            generation: u32_at(7),
            binding: u32_at(11),
            recording,
        })
    }
}
