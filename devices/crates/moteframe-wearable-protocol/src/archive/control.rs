//! Optional wearer-operated recording control v1. Encrypted ATT Write Request/Read,
//! with a fresh, independently verified wearer identity on every operation.
use super::{Request, Scope, num};
use crate::Status;

/// RFC 9562 byte order. Register only on devices implementing wearer recording controls.
pub const CHARACTERISTIC_UUID: [u8; 16] = [
    0xb2, 0x87, 0x1a, 0x53, 0x06, 0xb9, 0x49, 0x55, 0xb9, 0x5f, 0x76, 0x0a, 0x51, 0x1a, 0xb9, 0x37,
];

/// Wearer-selected purpose of the local session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Scheduled and manual short windows.
    Daily = 1,
    /// Full exercise session.
    Exercise,
    /// Full sleep observation.
    Sleep,
}
impl Mode {
    fn parse(code: u8) -> Result<Self, Status> {
        match code {
            1 => Ok(Self::Daily),
            2 => Ok(Self::Exercise),
            3 => Ok(Self::Sleep),
            _ => Err(Status::Format),
        }
    }
}
/// Ordered operations against the current wearer-owned recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Action {
    /// Add a manual window to a daily recording.
    Manual = 3,
    /// End the recording.
    Stop,
    /// Withdraw acquisition consent.
    Revoke,
}
/// Client command for the optional control characteristic.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Request a proposal on this device with the advertised next prepare sequence.
    Prepare([u8; 6], Mode, u32),
    /// Explicitly accept a previously displayed scope and mode.
    Consent(Mode, Scope),
    /// Decline a proposal.
    Decline(Mode, Scope),
    /// Operate on a current recording with its advertised next command sequence.
    Apply(Action, Scope, u32),
}
impl core::fmt::Debug for Command {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Command").finish_non_exhaustive()
    }
}
// Public, domain-separated correlation tags. Authenticated access is checked separately.
fn correlation(scope: Scope, domain: &[u8], value: &[u8]) -> [u8; 16] {
    use cmac::{Cmac, KeyInit, Mac};
    let mut key = [0; 18];
    scope.write(&mut key);
    let mut mac = Cmac::<aes::Aes128>::new((&[0u8; 16]).into());
    mac.update(domain);
    mac.update(&key);
    mac.update(value);
    mac.finalize().into_bytes().into()
}
impl Command {
    /// Encode up to 20 bytes. Apply correlates the entire active scope, operation and sequence.
    #[must_use]
    pub fn encode(self) -> Request {
        let mut bytes = [0; 20];
        let len = match self {
            Self::Prepare(device, mode, seq) => {
                bytes[1] = mode as u8;
                bytes[2..8].copy_from_slice(&device);
                bytes[8..12].copy_from_slice(&seq.to_le_bytes());
                12
            }
            Self::Consent(mode, scope) | Self::Decline(mode, scope) => {
                bytes[0] = if matches!(self, Self::Consent(..)) {
                    1
                } else {
                    2
                };
                bytes[1] = mode as u8;
                scope.write(&mut bytes[2..]);
                20
            }
            Self::Apply(action, scope, seq) => {
                bytes[0] = action as u8;
                bytes[1..5].copy_from_slice(&seq.to_le_bytes());
                let tag = correlation(scope, b"ARCHIVE-ACT1", &bytes[..5]);
                bytes[5..].copy_from_slice(&tag[..15]);
                20
            }
        };
        Request { bytes, len }
    }
    /// Decode for the physical device and its authenticated durable wearer binding.
    /// # Errors
    /// Reject malformed values, zero sequences, and commands for a different device.
    pub fn parse(
        raw: &[u8],
        device: [u8; 6],
        binding: u32,
        active: Option<Scope>,
    ) -> Result<Self, Status> {
        let (scope, cmd) = match raw {
            [0, mode, rest @ ..] if rest.len() == 10 => {
                let seq = sequence(&rest[6..])?;
                if rest[..6] != device {
                    return Err(Status::Forbidden);
                }
                return Ok(Self::Prepare(device, Mode::parse(*mode)?, seq));
            }
            [op @ (1 | 2), mode, rest @ ..] => {
                let scope = Scope::parse(rest)?;
                let mode = Mode::parse(*mode)?;
                (
                    scope,
                    if *op == 1 {
                        Self::Consent(mode, scope)
                    } else {
                        Self::Decline(mode, scope)
                    },
                )
            }
            [op @ 3..=5, rest @ ..] if rest.len() == 19 => {
                let scope = active.ok_or(Status::Expired)?;
                let seq = sequence(&rest[..4])?;
                let tag = correlation(scope, b"ARCHIVE-ACT1", &raw[..5]);
                if rest[4..] != tag[..15] {
                    return Err(Status::Forbidden);
                }
                let action = match op {
                    3 => Action::Manual,
                    4 => Action::Stop,
                    _ => Action::Revoke,
                };
                (scope, Self::Apply(action, scope, seq))
            }
            _ => return Err(Status::Format),
        };
        if scope.device != device || scope.binding != binding {
            return Err(Status::Forbidden);
        }
        if scope.recording == 0 {
            return Err(Status::Format);
        }
        Ok(cmd)
    }
}
fn sequence(bytes: &[u8]) -> Result<u32, Status> {
    let v = num(bytes)?;
    if v == 0 { Err(Status::Format) } else { Ok(v) }
}
/// Live view after authorization. For Idle/Offered the sequence reserves a proposal,
/// for Recording it applies one operation. None means sequence space exhausted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No current recording or accessible proposal.
    Idle(Option<u32>),
    /// Prepared on this live proof, awaiting explicit consent.
    Offered(Mode, Scope, Option<u32>),
    /// Active until stopped or revoked irrespective of phone connectivity.
    Recording(Mode, Scope, Option<u32>),
}
impl State {
    /// Encode a status read. The client supplies its authenticated peer's stable device ID.
    #[must_use]
    pub fn encode(self) -> Request {
        let mut bytes = [0; 20];
        let (end, seq) = match self {
            Self::Idle(seq) => (1, seq),
            Self::Offered(mode, s, seq) | Self::Recording(mode, s, seq) => {
                bytes[0] = mode as u8
                    + if matches!(self, Self::Recording(..)) {
                        3
                    } else {
                        0
                    };
                bytes[1..5].copy_from_slice(&s.generation.to_le_bytes());
                bytes[5..9].copy_from_slice(&s.binding.to_le_bytes());
                bytes[9..13].copy_from_slice(&s.recording.to_le_bytes());
                (13, seq)
            }
        };
        bytes[end..end + 4].copy_from_slice(&seq.unwrap_or(0).to_le_bytes());
        Request {
            bytes,
            len: if end == 1 { 5 } else { 17 },
        }
    }
    /// Parse one exact status. Zero is reserved for exhausted sequences.
    /// # Errors
    /// Reject invalid discriminants, truncated/extended values or zero recording IDs.
    pub fn parse(raw: &[u8], device: [u8; 6]) -> Result<Self, Status> {
        let seq = |v| num(v).map(|n| (n != 0).then_some(n));
        match raw {
            [0, rest @ ..] if rest.len() == 4 => Ok(Self::Idle(seq(rest)?)),
            [op @ 1..=6, rest @ ..] if rest.len() == 16 => {
                let scope = Scope {
                    device,
                    generation: num(&rest[..4])?,
                    binding: num(&rest[4..8])?,
                    recording: sequence(&rest[8..12])?,
                };
                let mode = Mode::parse(1 + (*op - 1) % 3)?;
                let next = seq(&rest[12..])?;
                Ok(if *op <= 3 {
                    Self::Offered(mode, scope, next)
                } else {
                    Self::Recording(mode, scope, next)
                })
            }
            _ => Err(Status::Format),
        }
    }
}

/// Separate encrypted characteristic for an explicit wear confirmation; RFC 9562 order.
pub const WEAR_UUID: [u8; 16] = [
    0xb1, 0x8b, 0xde, 0x0d, 0x30, 0x94, 0x47, 0xf6, 0x9c, 0xc7, 0x04, 0x30, 0x8f, 0x8f, 0x7f, 0x93,
];

/// Exact 20-byte value a wearer can echo once on the originating authenticated bearer.
/// Scope correlation uses a public key. The board independently validates permission,
/// the live physical observation and the one-use capability it kept on that connection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WearToken([u8; 20]);
impl core::fmt::Debug for WearToken {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WearToken").finish_non_exhaustive()
    }
}
impl WearToken {
    /// Build from a product-issued non-repeating observation serial and current supply epoch.
    #[must_use]
    pub fn for_scope(scope: Scope, epoch: u32, serial: u64) -> Self {
        let mut data = [0; 20];
        data[..8].copy_from_slice(&serial.to_le_bytes());
        data[8..12].copy_from_slice(&epoch.to_le_bytes());
        let tag = correlation(scope, b"ARCHIVE-WEAR1", &data[..12]);
        data[12..].copy_from_slice(&tag[..8]);
        Self(data)
    }
    /// Read an exact minimum-MTU ATT value.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 20]) -> Self {
        Self(bytes)
    }
    /// Bytes for the read response or the wearer's explicit confirmation write.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }
    /// Check the scope selected on the phone before showing the wearer a confirmation.
    #[must_use]
    pub fn matches_scope(self, scope: Scope) -> bool {
        let mut serial = [0; 8];
        serial.copy_from_slice(&self.0[..8]);
        let mut epoch = [0; 4];
        epoch.copy_from_slice(&self.0[8..12]);
        self == Self::for_scope(scope, u32::from_le_bytes(epoch), u64::from_le_bytes(serial))
    }
}
