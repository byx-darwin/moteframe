//! Typed App-side response validation. Keep the last request and durable
//! recording/ordinal/byte checkpoints independently of a BLE connection.
use super::{Bounds, Command, Id, Info, Part, num};
use crate::Status;
use core::fmt;

/// Borrowed fragment, matched against the pending index, part and offset.
pub struct Chunk<'a> {
    /// Byte offset in this part.
    pub offset: u32,
    /// Descriptor or payload data.
    pub part: Part,
    /// Bytes from the immutable record.
    pub bytes: &'a [u8],
}
impl fmt::Debug for Chunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk").finish_non_exhaustive()
    }
}
impl Chunk<'_> {
    /// Next offset after these bytes. Check before durably extending the per-ID checkpoint.
    /// # Errors
    /// Rejects empty progress before EOF, overflow, or bytes beyond the declared length.
    pub fn next_offset(&self, info: Info) -> Result<u32, Status> {
        let n = u32::try_from(self.bytes.len()).map_err(|_| Status::Format)?;
        let end = self.offset.checked_add(n).ok_or(Status::Format)?;
        let limit = self.part.length(info);
        if end > limit || n == 0 && end != limit {
            Err(Status::Format)
        } else {
            Ok(end)
        }
    }
}

/// Immutable page of little-endian u32 record indices.
pub struct Page<'a>(&'a [u8]);
impl fmt::Debug for Page<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page").finish_non_exhaustive()
    }
}
impl Page<'_> {
    /// Validate every index against the saved frozen manifest and page ordinal.
    /// # Errors
    /// Rejects a short empty response before the end, unexpected indices, or excess IDs.
    pub fn indices(
        &self,
        bounds: Bounds,
        ordinal: u32,
    ) -> Result<impl ExactSizeIterator<Item = u32> + '_, Status> {
        let bounds = bounds.validate()?;
        let remaining = bounds.count.checked_sub(ordinal).ok_or(Status::Format)?;
        let iter = self
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes);
        let count = u32::try_from(iter.len()).map_err(|_| Status::Format)?;
        if count > remaining
            || count == 0 && remaining > 0
            || iter
                .clone()
                .zip(0..)
                .any(|(id, i)| id != bounds.first + ordinal + i)
        {
            return Err(Status::Expired);
        }
        Ok(iter)
    }
}
/// Response to a single matched request.
#[derive(Debug)]
pub enum Reply<'a> {
    /// Version 1 selected.
    Hello,
    /// Frozen range for enumeration/restore.
    Bounds(Bounds),
    /// Included immutable IDs.
    Page(Page<'a>),
    /// Record lengths and expected payload CRC.
    Info(Info),
    /// Fragment matched to requested ID, part and offset.
    Data(Chunk<'a>),
    /// Scope armed for the second ACK write.
    Armed,
    /// Device durably accepted this receipt.
    Confirmed,
}
/// Validate the response opcode, status, echoed request fields and exact lengths.
/// # Errors
/// Returns the remote status, Format for malformed bytes, or Conflict on mismatched response.
pub fn decode_reply(cmd: Command, raw: &[u8]) -> Result<Reply<'_>, Status> {
    if raw.len() > 244 {
        return Err(Status::Format);
    }
    let [op, status, body @ ..] = raw else {
        return Err(Status::Format);
    };
    if *op != cmd.op() {
        return Err(Status::Conflict);
    }
    if *status != 0 {
        return Err(if body.is_empty() {
            Status::from_wire(*status).unwrap_or(Status::Format)
        } else {
            Status::Format
        });
    }
    match cmd {
        Command::Hello if body == [1] => Ok(Reply::Hello),
        Command::Open(_) | Command::Restore(_) if body.len() == 8 => {
            let b = Bounds {
                first: num(&body[..4])?,
                count: num(&body[4..])?,
            }
            .validate()?;
            if matches!(cmd,Command::Restore(want) if b!=want) {
                return Err(Status::Conflict);
            }
            Ok(Reply::Bounds(b))
        }
        Command::Page(ordinal)
            if body.len() >= 5
                && num(&body[..4])? == ordinal
                && body.len() == 5 + 4 * usize::from(body[4]) =>
        {
            Ok(Reply::Page(Page(&body[5..])))
        }
        Command::Info(index) if body.len() == 18 && num(&body[..4])? == index => {
            let info = Info {
                descriptor_bytes: u16::from_le_bytes([body[4], body[5]]),
                payload_bytes: num(&body[6..10])?,
                crc32: num(&body[10..14])?,
                descriptor_crc32: num(&body[14..18])?,
            };
            if info.payload_bytes == 0 && info.crc32 != 0 {
                return Err(Status::Format);
            }
            Ok(Reply::Info(info))
        }
        Command::Read {
            index,
            part,
            offset,
        } if body.len() >= 9
            && num(&body[..4])? == index
            && body[4] == part as u8
            && num(&body[5..9])? == offset =>
        {
            Ok(Reply::Data(Chunk {
                part,
                offset,
                bytes: &body[9..],
            }))
        }
        Command::AckScope(_) if body.is_empty() => Ok(Reply::Armed),
        Command::Confirm { index, crc32, .. }
            if body.len() == 8 && num(&body[..4])? == index && num(&body[4..])? == crc32 =>
        {
            Ok(Reply::Confirmed)
        }
        _ => Err(Status::Format),
    }
}
/// Check complete sizes and IEEE CRC-32 before invoking the App's durable commit.
/// The sink must validate its descriptor format and ownership, refuse conflicting
/// duplicates and return success only after the transaction commits. Resend
/// the returned ordered pair on an authorized link after loss of the final ACK.
/// # Errors
/// Returns Format for incomplete/corrupt bytes or the durable sink's failure.
pub fn verify_and_store(
    id: Id,
    info: Info,
    descriptor: &[u8],
    payload: &[u8],
    commit: impl FnOnce(Id, &[u8], &[u8]) -> Result<(), Status>,
) -> Result<[Command; 2], Status> {
    if descriptor.len() != usize::from(info.descriptor_bytes)
        || u32::try_from(payload.len()) != Ok(info.payload_bytes)
    {
        return Err(Status::Format);
    }
    if super::checksum(descriptor) != info.descriptor_crc32
        || super::checksum(payload) != info.crc32
    {
        return Err(Status::Format);
    }
    commit(id, descriptor, payload)?;
    Ok([
        Command::AckScope(id.scope),
        Command::Confirm {
            index: id.index,
            crc32: info.crc32,
            tag: super::AckTag::from_receipt(id, info.crc32),
        },
    ])
}
