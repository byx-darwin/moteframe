//! Dedicated OTA ATT Write Request values (§11–13). No application CRC-8 is appended.
use crate::{Session, Status};
use core::fmt;
/// One validated OTA write. The receiver still checks approved SHA-256, layout, sequence and offsets.
pub enum OtaFrame<'a> {
    /// Start a permitted image from zero.
    Begin {
        /// Raw image size.
        length: u32,
        /// IEEE CRC-32 of the entire image.
        crc32: u32,
    },
    /// Consecutive raw image bytes.
    Data {
        /// Relative byte offset.
        offset: u32,
        /// Nonempty image fragment.
        bytes: &'a [u8],
    },
    /// Verify and publish the candidate.
    Finish,
    /// Reconnect at a confirmed 4096-byte boundary.
    Resume {
        /// Same image size as BEGIN.
        length: u32,
        /// Same image CRC as BEGIN.
        crc32: u32,
        /// Last confirmed sector boundary.
        offset: u32,
    },
}
impl fmt::Debug for OtaFrame<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Begin { .. } => "Begin",
            Self::Data { .. } => "Data",
            Self::Finish => "Finish",
            Self::Resume { .. } => "Resume",
        })
    }
}
impl<'a> OtaFrame<'a> {
    /// Parse one complete ATT value using the effective negotiated write length.
    /// # Errors
    /// Returns Format for malformed frames, unsupported opcodes or invalid bounds.
    pub fn parse(bytes: &'a [u8], value_limit: u16) -> Result<Self, Status> {
        if bytes.len() > usize::from(value_limit.min(244)) {
            return Err(Status::Format);
        }
        let u = |s: &[u8]| {
            s.try_into()
                .map(u32::from_le_bytes)
                .map_err(|_| Status::Format)
        };
        match bytes {
            [1, manifest @ ..] if manifest.len() == 8 => {
                let length = u(&manifest[..4])?;
                if length == 0 {
                    return Err(Status::Format);
                }
                Ok(Self::Begin {
                    length,
                    crc32: u(&manifest[4..])?,
                })
            }
            [2, tail @ ..] if tail.len() > 4 => {
                let offset = u(&tail[..4])?;
                let data = &tail[4..];
                offset
                    .checked_add(u32::try_from(data.len()).map_err(|_| Status::Format)?)
                    .ok_or(Status::Format)?;
                Ok(Self::Data {
                    offset,
                    bytes: data,
                })
            }
            [3] => Ok(Self::Finish),
            [4, m @ ..] if m.len() == 12 => {
                let length = u(&m[..4])?;
                let offset = u(&m[8..])?;
                if length == 0 || offset > length || !offset.is_multiple_of(4096) {
                    return Err(Status::Format);
                }
                Ok(Self::Resume {
                    length,
                    crc32: u(&m[4..8])?,
                    offset,
                })
            }
            _ => Err(Status::Format),
        }
    }
}
impl Session {
    /// Authorize *each* product OTA ATT write against this link's installation; even
    /// an idempotent FINISH or resumed verification must pass. Feed successful values
    /// to the existing manifest-pinning OTA receiver and return its actual ATT result.
    /// # Errors
    /// Returns Unauthenticated, Forbidden or Format before receiver or storage access.
    pub fn authorize_ota<'a>(
        &self,
        value: &'a [u8],
        limit: u16,
        allowed: impl FnOnce(&[u8; 16]) -> bool,
    ) -> Result<OtaFrame<'a>, Status> {
        let id = self.installation().ok_or(Status::Unauthenticated)?;
        if !allowed(id) {
            return Err(Status::Forbidden);
        }
        OtaFrame::parse(value, limit)
    }
}
