//! Optional authenticated recording archive extension, revision 1. Each ATT value
//! fits the negotiated limit (20..=244 bytes). Implementations supply their
//! own immutable descriptors, durable journal and per-recording permissions.
use crate::Status;
use core::fmt;
mod client;
pub mod control;
pub mod home;
/// Optional archive characteristic UUID in RFC 9562 network byte order.
/// Register under the product's basic-revision-2 service with READ and WRITE REQUEST.
pub const CHARACTERISTIC_UUID: [u8; 16] = [
    0x30, 0x02, 0xc0, 0x28, 0x0d, 0xb4, 0x40, 0xb5, 0xa1, 0x49, 0xa2, 0x7b, 0x62, 0x65, 0xf1, 0x2c,
];
pub use client::{Chunk, Reply, decode_reply, verify_and_store};

/// Durable recording namespace allocated by the product.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    /// Stable device identity.
    pub device: [u8; 6],
    /// Durable storage generation.
    pub generation: u32,
    /// Binding in force when the recording was captured.
    pub binding: u32,
    /// Recording within this device/generation/binding.
    pub recording: u32,
}
impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope").finish_non_exhaustive()
    }
}
impl Scope {
    fn parse(data: &[u8]) -> Result<Self, Status> {
        if data.len() != 18 {
            return Err(Status::Format);
        }
        Ok(Self {
            device: data[..6].try_into().map_err(|_| Status::Format)?,
            generation: num(&data[6..10])?,
            binding: num(&data[10..14])?,
            recording: num(&data[14..18])?,
        })
    }
    fn write(self, dst: &mut [u8]) {
        dst[..6].copy_from_slice(&self.device);
        dst[6..10].copy_from_slice(&self.generation.to_le_bytes());
        dst[10..14].copy_from_slice(&self.binding.to_le_bytes());
        dst[14..18].copy_from_slice(&self.recording.to_le_bytes());
    }
}
fn num(bytes: &[u8]) -> Result<u32, Status> {
    Ok(u32::from_le_bytes(
        bytes.try_into().map_err(|_| Status::Format)?,
    ))
}

/// One immutable record. Reuse requires a different storage generation or recording.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Id {
    /// Complete acquisition namespace.
    pub scope: Scope,
    /// Sequential ID within the recording.
    pub index: u32,
}
impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Id").finish_non_exhaustive()
    }
}

/// High-water snapshot of a contiguous committed range.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// First included record index. Zero for an empty view.
    pub first: u32,
    /// Total included records.
    pub count: u32,
}
impl fmt::Debug for Bounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bounds")
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

impl Bounds {
    /// Reject overflow or a noncanonical empty view.
    /// # Errors
    /// Returns Format for an unrepresentable range.
    pub fn validate(self) -> Result<Self, Status> {
        if self.count == 0 && self.first != 0
            || self.count != 0 && self.first.checked_add(self.count - 1).is_none()
        {
            Err(Status::Format)
        } else {
            Ok(self)
        }
    }
    fn contains(self, index: u32) -> bool {
        index
            .checked_sub(self.first)
            .is_some_and(|n| n < self.count)
    }
    fn last(self) -> Option<u32> {
        self.count
            .checked_sub(1)
            .and_then(|n| self.first.checked_add(n))
    }
}

/// Immutable record lengths in bytes and expected payload checksum.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// Length of the product-decoded descriptor.
    pub descriptor_bytes: u16,
    /// Length of the immutable raw payload, including zero-byte events.
    pub payload_bytes: u32,
    /// IEEE CRC-32 of exactly the descriptor bytes.
    pub descriptor_crc32: u32,
    /// IEEE CRC-32 of exactly the payload bytes.
    pub crc32: u32,
}
impl fmt::Debug for Info {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Info")
            .field("descriptor_bytes", &self.descriptor_bytes)
            .field("payload_bytes", &self.payload_bytes)
            .finish_non_exhaustive()
    }
}

/// Requested byte array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Part {
    /// Product-defined immutable descriptor.
    Descriptor,
    /// Immutable raw payload.
    Payload,
}
impl Part {
    fn parse(b: u8) -> Result<Self, Status> {
        match b {
            0 => Ok(Self::Descriptor),
            1 => Ok(Self::Payload),
            _ => Err(Status::Format),
        }
    }
    fn length(self, info: Info) -> u32 {
        match self {
            Self::Descriptor => info.descriptor_bytes.into(),
            Self::Payload => info.payload_bytes,
        }
    }
}

/// Device-owned adapters. The BLE foreground serializes these callbacks with
/// permission updates, snapshots, journal mutations and immediate ATT handoff.
pub trait Source {
    /// Check the actual device, caller installation and the acquisition-time binding/grant.
    fn permitted(&self, installation: &[u8; 16], scope: Scope) -> bool;
    /// Freeze a coherent, contiguous range of unconfirmed immutable records.
    /// # Errors
    /// Return Expired for holes or a stale storage generation.
    fn open(&mut self, scope: Scope) -> Result<Bounds, Status>;
    /// Inspect one committed record.
    /// # Errors
    /// Return Expired if reclaimed or lost, or a storage error.
    fn info(&mut self, id: Id) -> Result<Info, Status>;
    /// Fill all requested bytes of one immutable record at a checked byte offset.
    /// # Errors
    /// Return Expired for missing records or a read error without sending any bytes.
    fn read(&mut self, id: Id, part: Part, offset: u32, out: &mut [u8]) -> Result<(), Status>;
    /// Atomically confirm exactly this ID and checksum. Replays of the same
    /// already-committed receipt must succeed without reclaiming another record.
    /// # Errors
    /// Reject conflicts, missing records without a prior receipt, or an uncertain commit.
    fn confirm(&mut self, id: Id, crc32: u32) -> Result<(), Status>;
    /// Check a previously persisted receipt outside the new snapshot, after the final
    /// acknowledgement was lost. This operation must never release a pending record.
    /// # Errors
    /// Return Expired for unknown receipts and Conflict for mismatching checksums.
    fn replay(&mut self, _id: Id, _crc32: u32) -> Result<(), Status> {
        Err(Status::Expired)
    }
}

/// Public cross-fragment correlation value. It cannot grant access to a recording.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AckTag([u8; 11]);
impl fmt::Debug for AckTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AckTag").finish_non_exhaustive()
    }
}
impl AckTag {
    fn from_receipt(id: Id, crc: u32) -> Self {
        use cmac::{Cmac, KeyInit, Mac};
        let mut mac = Cmac::<aes::Aes128>::new((&[0u8; 16]).into());
        let mut scope = [0; 18];
        id.scope.write(&mut scope);
        mac.update(b"ARCHIVE-ACK1");
        mac.update(&scope);
        mac.update(&id.index.to_le_bytes());
        mac.update(&crc.to_le_bytes());
        let mut tag = [0; 11];
        tag.copy_from_slice(&mac.finalize().into_bytes()[..11]);
        Self(tag)
    }
}

/// IEEE CRC-32 (ISO-HDLC), with initial and final complements.
#[must_use]
pub fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// Client request. The physical connection permits one outstanding request.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Negotiate extension revision 1.
    Hello,
    /// Freeze the current authorized scope.
    Open(Scope),
    /// Read a page at the given zero-based ordinal of the frozen snapshot.
    Page(u32),
    /// Inspect one included record.
    Info(u32),
    /// Read at most one negotiated chunk.
    Read {
        /// Included record index.
        index: u32,
        /// Descriptor or raw bytes.
        part: Part,
        /// Byte offset in that part.
        offset: u32,
    },
    /// First ACK write includes the full durable acquisition scope.
    AckScope(Scope),
    /// Immediately following ACK write supplies the record and whole-payload checksum.
    Confirm {
        /// Record index in the armed namespace.
        index: u32,
        /// Checksum from the durable client receipt.
        crc32: u32,
        /// Correlates this fragment with the complete immutable identity and checksum.
        tag: AckTag,
    },
    /// Reopen the frozen bounds saved by the App after reconnect and OPEN.
    Restore(Bounds),
}
impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("opcode", &self.op())
            .finish_non_exhaustive()
    }
}

impl Command {
    fn op(self) -> u8 {
        match self {
            Self::Hello => 0,
            Self::Open(_) => 1,
            Self::Page(_) => 2,
            Self::Info(_) => 3,
            Self::Read { .. } => 4,
            Self::AckScope(_) => 5,
            Self::Confirm { .. } => 6,
            Self::Restore(_) => 7,
        }
    }
    /// Encode one complete request, including OPEN at the minimum ATT MTU.
    #[must_use]
    pub fn encode(self) -> Request {
        let mut bytes = [0; 20];
        bytes[0] = self.op();
        let len = match self {
            Self::Hello => {
                bytes[1] = 1;
                2
            }
            Self::Open(s) => {
                bytes[1] = 1;
                s.write(&mut bytes[2..20]);
                20
            }
            Self::Page(n) | Self::Info(n) => {
                bytes[1..5].copy_from_slice(&n.to_le_bytes());
                5
            }
            Self::Read {
                index,
                part,
                offset,
            } => {
                bytes[1..5].copy_from_slice(&index.to_le_bytes());
                bytes[5] = part as u8;
                bytes[6..10].copy_from_slice(&offset.to_le_bytes());
                10
            }
            Self::AckScope(s) => {
                s.write(&mut bytes[1..19]);
                19
            }
            Self::Confirm { index, crc32, tag } => {
                bytes[1..5].copy_from_slice(&index.to_le_bytes());
                bytes[5..9].copy_from_slice(&crc32.to_le_bytes());
                bytes[9..20].copy_from_slice(&tag.0);
                20
            }
            Self::Restore(b) => {
                bytes[1..5].copy_from_slice(&b.first.to_le_bytes());
                bytes[5..9].copy_from_slice(&b.count.to_le_bytes());
                9
            }
        };
        Request { bytes, len }
    }
    /// Decode one complete ATT request.
    /// # Errors
    /// Rejects unsupported versions/opcodes, invalid lengths or noncanonical spans.
    pub fn parse(raw: &[u8]) -> Result<Self, Status> {
        Ok(match raw {
            [0, 1] => Self::Hello,
            [1, 1, s @ ..] => Self::Open(Scope::parse(s)?),
            [0 | 1, version, ..] if *version != 1 => return Err(Status::Unsupported),
            [2, n @ ..] => Self::Page(num(n)?),
            [3, n @ ..] => Self::Info(num(n)?),
            [4, b @ ..] if b.len() == 9 => Self::Read {
                index: num(&b[..4])?,
                part: Part::parse(b[4])?,
                offset: num(&b[5..])?,
            },
            [5, s @ ..] => Self::AckScope(Scope::parse(s)?),
            [6, n @ ..] if n.len() == 19 => Self::Confirm {
                index: num(&n[..4])?,
                crc32: num(&n[4..8])?,
                tag: AckTag(n[8..].try_into().map_err(|_| Status::Format)?),
            },
            [7, n @ ..] if n.len() == 8 => Self::Restore(
                Bounds {
                    first: num(&n[..4])?,
                    count: num(&n[4..])?,
                }
                .validate()?,
            ),
            [op, ..] if *op > 7 => return Err(Status::Unsupported),
            _ => return Err(Status::Format),
        })
    }
}

/// Bounded encoded command, with redacted diagnostics.
pub struct Request {
    bytes: [u8; 20],
    len: u8,
}
impl Request {
    /// Complete ATT write value.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request").finish_non_exhaustive()
    }
}

/// Metadata for one secure ATT bearer; no payload or descriptor is queued.
#[derive(Default)]
pub(crate) struct Archive {
    view: Option<(Scope, Bounds)>,
    pending: Option<Command>,
    armed: bool,
}
impl fmt::Debug for Archive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Archive").finish_non_exhaustive()
    }
}
impl Archive {
    pub(crate) fn discard_pending_request(&mut self) {
        self.pending = None;
    }

    pub(crate) fn request(
        &mut self,
        source: &impl Source,
        installation: &[u8; 16],
        raw: &[u8],
    ) -> Result<(), Status> {
        if self.pending.is_some() {
            return Err(Status::Conflict);
        }
        let cmd = Command::parse(raw).inspect_err(|_| self.armed = false)?;
        if !matches!(cmd, Command::Confirm { .. }) {
            self.armed = false;
        }
        self.check(source, installation, cmd)?;
        self.pending = Some(cmd);
        Ok(())
    }
    fn check(&mut self, s: &impl Source, who: &[u8; 16], cmd: Command) -> Result<(), Status> {
        let scope = match cmd {
            Command::Hello => return Ok(()),
            Command::Open(scope) => scope,
            Command::AckScope(scope) => {
                if self.view.map(|v| v.0) != Some(scope) {
                    return Err(Status::Conflict);
                }
                scope
            }
            _ => self.view.ok_or(Status::Conflict)?.0,
        };
        if !s.permitted(who, scope) {
            *self = Self::default();
            return Err(Status::Forbidden);
        }
        Ok(())
    }

    pub(crate) fn reply(
        &mut self,
        s: &mut impl Source,
        who: &[u8; 16],
        limit: usize,
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        let cmd = self.pending.take().ok_or(Status::Conflict)?;
        self.check(s, who, cmd)?;
        let mut reply = [0; 244];
        reply[0] = cmd.op();
        let bytes = match self.answer(s, cmd, &mut reply[2..limit]) {
            Ok(n) => 2 + n,
            Err(e) => {
                reply[1] = e as u8;
                2
            }
        };
        send(&reply[..bytes])
    }
    fn answer(
        &mut self,
        s: &mut impl Source,
        cmd: Command,
        out: &mut [u8],
    ) -> Result<usize, Status> {
        if let Command::Hello = cmd {
            out[0] = 1;
            return Ok(1);
        }
        if let Command::Open(scope) = cmd {
            self.view = None;
            let bounds = s.open(scope)?.validate()?;
            self.view = Some((scope, bounds));
            return Ok(put_bounds(bounds, out));
        }
        let (scope, bounds) = self.view.ok_or(Status::Conflict)?;
        let id = |index| {
            if bounds.contains(index) {
                Ok(Id { scope, index })
            } else {
                Err(Status::Expired)
            }
        };
        match cmd {
            Command::Restore(want) => {
                if want.last() > bounds.last() {
                    return Err(Status::Expired);
                }
                self.view = Some((scope, want));
                Ok(put_bounds(want, out))
            }
            Command::Page(ordinal) => {
                let remaining = bounds.count.checked_sub(ordinal).ok_or(Status::Format)?;
                out[..4].copy_from_slice(&ordinal.to_le_bytes());
                let n = usize::try_from(remaining)
                    .unwrap_or(usize::MAX)
                    .min((out.len() - 5) / 4);
                out[4] = u8::try_from(n).map_err(|_| Status::Format)?;
                for (step, cell) in (0..).zip(out[5..5 + n * 4].as_chunks_mut::<4>().0.iter_mut()) {
                    cell.copy_from_slice(&(bounds.first + ordinal + step).to_le_bytes());
                }
                Ok(5 + n * 4)
            }
            Command::Info(index) => {
                let info = s.info(id(index)?)?;
                out[..4].copy_from_slice(&index.to_le_bytes());
                out[4..6].copy_from_slice(&info.descriptor_bytes.to_le_bytes());
                out[6..10].copy_from_slice(&info.payload_bytes.to_le_bytes());
                out[10..14].copy_from_slice(&info.crc32.to_le_bytes());
                out[14..18].copy_from_slice(&info.descriptor_crc32.to_le_bytes());
                Ok(18)
            }
            Command::Read {
                index,
                part,
                offset,
            } => {
                let id = id(index)?;
                let total = part.length(s.info(id)?);
                let left = total.checked_sub(offset).ok_or(Status::Format)?;
                let n = usize::try_from(left)
                    .unwrap_or(usize::MAX)
                    .min(out.len() - 9);
                out[..4].copy_from_slice(&index.to_le_bytes());
                out[4] = part as u8;
                out[5..9].copy_from_slice(&offset.to_le_bytes());
                s.read(id, part, offset, &mut out[9..9 + n])?;
                Ok(9 + n)
            }
            Command::AckScope(_) => {
                self.armed = true;
                Ok(0)
            }
            Command::Confirm { index, crc32, tag } => {
                if !core::mem::take(&mut self.armed) {
                    return Err(Status::Conflict);
                }
                let record = Id { scope, index };
                if tag != AckTag::from_receipt(record, crc32) {
                    return Err(Status::Conflict);
                }
                if bounds.contains(index) {
                    s.confirm(record, crc32)?;
                } else {
                    s.replay(record, crc32)?;
                }
                out[..4].copy_from_slice(&index.to_le_bytes());
                out[4..8].copy_from_slice(&crc32.to_le_bytes());
                Ok(8)
            }
            Command::Open(_) | Command::Hello => Err(Status::Format),
        }
    }
}
fn put_bounds(b: Bounds, out: &mut [u8]) -> usize {
    out[..4].copy_from_slice(&b.first.to_le_bytes());
    out[4..8].copy_from_slice(&b.count.to_le_bytes());
    8
}
