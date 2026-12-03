//! Wearer home snapshot, v1. Read following a device-only or exact-recording selection.
use super::{Request, Scope};
use crate::Status;

/// RFC 9562 byte order. Encrypted READ and WRITE REQUEST, restricted to the bound wearer.
pub const CHARACTERISTIC_UUID: [u8; 16] = [
    0x41, 0x42, 0xbe, 0xad, 0x55, 0xd9, 0x40, 0x7f, 0xaf, 0x17, 0xa1, 0x07, 0xbd, 0xf5, 0x39, 0x76,
];

/// Per-bearer selection. Discard on loss of proof, reconnect or binding change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    /// Supply status with no selected recording.
    Device,
    /// Select the complete namespace for recording status.
    Recording(Scope),
}
impl Select {
    /// Encode a one- or nineteen-byte ATT write value.
    #[must_use]
    pub fn encode(self) -> Request {
        let mut bytes = [0; 20];
        let len = if let Self::Recording(scope) = self {
            bytes[0] = 1;
            scope.write(&mut bytes[1..19]);
            19
        } else {
            1
        };
        Request { bytes, len }
    }
    /// Parse one complete selection before checking its durable owner.
    /// # Errors
    /// Rejects unknown or malformed operations and unused recording number zero.
    pub fn parse(data: &[u8]) -> Result<Self, Status> {
        match data {
            [0] => Ok(Self::Device),
            [1, raw @ ..] => {
                let scope = Scope::parse(raw)?;
                if scope.recording == 0 {
                    return Err(Status::Format);
                }
                Ok(Self::Recording(scope))
            }
            _ => Err(Status::Format),
        }
    }
}
/// Current, verified charger observation. `NoExternal` describes input power only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Supply {
    /// No coherent current observation.
    Unknown,
    /// No valid external source.
    NoExternal,
    /// Valid external source with no active charge cycle.
    ExternalIdle,
    /// Precharge reported by charger.
    Precharge,
    /// Active charge cycle.
    Charging,
    /// Charge completion reported by charger.
    Done,
    /// An observed charger fault.
    Fault,
}
/// Open gap in one selected recording lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Gap {
    /// Source data could not be archived due to capacity.
    Full = 1,
    /// Optical emission or acquisition paused.
    OpticsPaused,
    /// Observed sensor loss.
    SensorLoss,
}
/// One coherent live response for the authorized view. Unknown and zero remain distinct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Current input and charge state.
    pub supply: Supply,
    /// The response belongs to this link's selected complete recording.
    pub selected: bool,
    /// Green, infrared, XYZ. Outer None means their states are unavailable.
    pub gaps: Option<[Option<Gap>; 3]>,
    /// Latest durably archived sample on this recording's boot clock, µs.
    pub last_us: Option<u64>,
    /// Current number of committed records still awaiting phone acknowledgement.
    pub pending: Option<u32>,
}
impl Summary {
    /// Encode exactly 16 bytes. A device-only response omits every recording field.
    #[must_use]
    pub fn encode(self) -> Request {
        let mut bytes = [0; 20];
        bytes[0] = 1;
        bytes[1] = self.supply as u8;
        if self.selected {
            bytes[2] = 1;
            if let Some(t) = self.last_us {
                bytes[2] |= 2;
                bytes[4..12].copy_from_slice(&t.to_le_bytes());
            }
            if let Some(n) = self.pending {
                bytes[2] |= 4;
                bytes[12..16].copy_from_slice(&n.to_le_bytes());
            }
            if let Some(gaps) = self.gaps {
                bytes[2] |= 8;
                for (i, g) in gaps.iter().enumerate() {
                    bytes[3] |= g.map_or(0, |reason| reason as u8) << (2 * i);
                }
            }
        }
        Request { bytes, len: 16 }
    }
    /// Decode a complete ATT read response for the current proof and selection.
    /// # Errors
    /// Reject unknown versions/flags/enumerations, and bytes in absent fields.
    pub fn parse(raw: &[u8]) -> Result<Self, Status> {
        let [1, supply, flags, gap, data @ ..] = raw else {
            return Err(Status::Format);
        };
        let supply = match supply {
            0 => Supply::Unknown,
            1 => Supply::NoExternal,
            2 => Supply::ExternalIdle,
            3 => Supply::Precharge,
            4 => Supply::Charging,
            5 => Supply::Done,
            6 => Supply::Fault,
            _ => return Err(Status::Format),
        };
        if data.len() != 12
            || flags & !15 != 0
            || gap & 0xc0 != 0
            || (*flags != 0 && flags & 1 == 0)
            || (flags & 8 == 0 && *gap != 0)
        {
            return Err(Status::Format);
        }
        let t = u64::from_le_bytes(data[..8].try_into().map_err(|_| Status::Format)?);
        let n = super::num(&data[8..])?;
        if (flags & 2 == 0 && t != 0) || (flags & 4 == 0 && n != 0) {
            return Err(Status::Format);
        }
        let gaps = (flags & 8 != 0).then(|| {
            core::array::from_fn(|i| match (gap >> (2 * i)) & 3 {
                1 => Some(Gap::Full),
                2 => Some(Gap::OpticsPaused),
                3 => Some(Gap::SensorLoss),
                _ => None,
            })
        });
        Ok(Self {
            supply,
            selected: flags & 1 != 0,
            gaps,
            last_us: (flags & 2 != 0).then_some(t),
            pending: (flags & 4 != 0).then_some(n),
        })
    }
}
