//! Wearable BLE application protocol, basic revision 2. One control frame per GATT value.
#![no_std]
#![forbid(unsafe_code)]
use core::fmt;
mod auth;
pub use auth::{Authenticator, SoftwareAuth, device_proof, installation_key};

/// Business reply status (§03). Success is encoded separately as zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    /// Current BLE connection has not completed App authentication.
    Unauthenticated = 1,
    /// Proof was invalid, consumed or expired.
    AuthFailed,
    /// Invalid message length, encoding or parameter.
    Format,
    /// Busy, unavailable, or dependency not ready.
    Unavailable,
    /// This device does not implement the operation.
    Unsupported,
    /// No matching data exists.
    NoData,
    /// History record or generation expired.
    Expired,
    /// State or offset conflicts with the operation.
    Conflict,
    /// Additional permission is required.
    Forbidden,
    /// Write/readback of persistent configuration failed.
    SaveFailed,
}

/// CRC-8/SMBUS over the value before its final byte.
#[must_use]
pub fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Bounded control value. Its Debug representation redacts all bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; 20],
    len: u8,
}
impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("length", &self.len)
            .finish_non_exhaustive()
    }
}
impl Frame {
    /// Construct a control frame. The payload includes the status for replies.
    ///
    /// # Errors
    /// Returns Format when the encoded frame would exceed 20 bytes.
    pub fn new(group: u8, cmd: u8, payload: &[u8]) -> Result<Self, Status> {
        if payload.len() > 17 {
            return Err(Status::Format);
        }
        let mut bytes = [0; 20];
        bytes[..2].copy_from_slice(&[group, cmd]);
        let end = 2 + payload.len();
        bytes[2..end].copy_from_slice(payload);
        bytes[end] = crc8(&bytes[..end]);
        Ok(Self {
            bytes,
            len: u8::try_from(end + 1).map_err(|_| Status::Format)?,
        })
    }
    /// Encoded GATT value, including its CRC.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
    /// Decode a control value with valid length and CRC.
    #[must_use]
    pub fn decode(value: &[u8]) -> Option<(u8, u8, &[u8])> {
        let (&check, body) = value.split_last()?;
        if !(2..20).contains(&body.len()) || crc8(body) != check {
            return None;
        }
        Some((body[0], body[1], &body[2..]))
    }
}
/// Credential state belongs exclusively to one physical connection.
#[derive(Default)]
pub struct Session {
    ready: bool,
    pending: Option<Challenge>,
    installation: Option<[u8; 16]>,
}
struct Challenge {
    installation: [u8; 16],
    nonce: [u8; 16],
    issued: u64,
}
impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("authenticated", &self.installation.is_some())
            .finish_non_exhaustive()
    }
}
impl Session {
    /// Initially disconnected and unauthenticated.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Update from trusted BLE stack callbacks on encryption and control CCCD changes.
    pub fn set_link(&mut self, encrypted: bool, control_subscribed: bool) {
        self.ready = encrypted && control_subscribed;
        if !self.ready {
            self.clear();
        }
    }
    fn clear(&mut self) {
        self.pending = None;
        self.installation = None;
    }
    /// Call before reusing a connection handle or notifying a new subscriber.
    pub fn disconnect(&mut self) {
        self.ready = false;
        self.clear();
    }
    /// Verified installation on the current link.
    #[must_use]
    pub fn installation(&self) -> Option<&[u8; 16]> {
        self.installation.as_ref()
    }
    /// Authenticate then dispatch valid business commands. Returns a control notification, or
    /// None for corrupted/truncated input or when the secure notification path isn't ready.
    /// The output buffer is borrowed only for this call. Caller supplies a monotonic millisecond clock.
    pub fn control(
        &mut self,
        now_ms: u64,
        value: &[u8],
        auth: &mut impl Authenticator,
        dispatch: impl FnOnce(&[u8; 16], u8, u8, &[u8], &mut [u8; 16]) -> Result<usize, Status>,
    ) -> Option<Frame> {
        if !self.ready {
            return None;
        }
        let (&check, body) = value.split_last()?;
        if body.len() < 2 || crc8(body) != check {
            return None;
        }
        let (g, c) = (body[0], body[1]);
        let mut result = [0; 17];
        let mut out = [0; 16];
        let response = if value.len() > 20 {
            Err(Status::Format)
        } else if g == 0 && c == 1 {
            self.clear();
            self.challenge(now_ms, &body[2..], auth, &mut out)
        } else if g == 0 && c == 2 {
            self.installation = None;
            self.prove(now_ms, &body[2..], auth).map(|()| 0)
        } else if let Some(i) = &self.installation {
            if g == 0 || !(1..0x80).contains(&c) {
                Err(Status::Unsupported)
            } else {
                dispatch(i, g, c, &body[2..], &mut out)
            }
        } else {
            Err(Status::Unauthenticated)
        };
        let n = match response {
            Ok(n) if n <= out.len() => {
                result[1..=n].copy_from_slice(&out[..n]);
                n + 1
            }
            Ok(_) => {
                result[0] = Status::Unavailable as u8;
                1
            }
            Err(e) => {
                result[0] = e as u8;
                1
            }
        };
        Frame::new(g, c, &result[..n]).ok()
    }
    fn challenge(
        &mut self,
        now: u64,
        args: &[u8],
        auth: &mut impl Authenticator,
        out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        let installation = args.try_into().map_err(|_| Status::Format)?;
        let nonce = auth.challenge()?;
        self.pending = Some(Challenge {
            installation,
            nonce,
            issued: now,
        });
        *out = nonce;
        Ok(16)
    }
    fn prove(
        &mut self,
        now: u64,
        args: &[u8],
        auth: &mut impl Authenticator,
    ) -> Result<(), Status> {
        let pending = self.pending.take();
        let proof = args.try_into().map_err(|_| Status::Format)?;
        let p = pending.ok_or(Status::AuthFailed)?;
        if now.checked_sub(p.issued).is_none_or(|ms| ms >= 10_000) {
            return Err(Status::AuthFailed);
        }
        auth.verify(&p.installation, &p.nonce, proof)?;
        self.installation = Some(p.installation);
        Ok(())
    }
}
#[cfg(feature = "archive")]
pub mod archive;
pub mod business;
pub mod client;
pub mod endpoint;
pub mod history;
pub mod ota;
pub mod raw;
impl Status {
    /// Known nonzero status codes; zero indicates success and has command-specific data.
    #[must_use]
    pub const fn from_wire(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::Unauthenticated,
            2 => Self::AuthFailed,
            3 => Self::Format,
            4 => Self::Unavailable,
            5 => Self::Unsupported,
            6 => Self::NoData,
            7 => Self::Expired,
            8 => Self::Conflict,
            9 => Self::Forbidden,
            10 => Self::SaveFailed,
            _ => return None,
        })
    }
}
