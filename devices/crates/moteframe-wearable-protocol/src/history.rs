//! Revision 2 history records and one allocation-free transfer per BLE connection.
//!
//! A product supplies immutable, completed records. The App owns its durable
//! cursor and the original (device, generation, kind, window, high, count).
//! On a five-second gap the App retries from the first missing byte, or repeats
//! the same batch cursor, up to twice. Opening another query discards queued data.
#[path = "history/client.rs"]
pub mod client;
#[cfg(feature = "skin-history")]
pub mod skin;

use crate::Status;
use core::fmt;

/// History content types defined by group 04.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HistoryKind {
    /// UTC and heart rate (U16 beats/min).
    HeartRate = 1,
    /// UTC and blood glucose (U16 tenths of mmol/L).
    Glucose,
    /// UTC, systolic, diastolic and pulse (three U16 values).
    BloodPressure,
    /// UTC, oxygen saturation and perfusion index (two U16 tenths of a percent).
    Oxygen,
    /// UTC and stress score (U8, 0–100).
    Stress,
    /// UTC and RMSSD (U16 milliseconds).
    Hrv,
    /// Start and end UTC (U32), followed by stage (U8).
    Sleep,
    /// Start UTC, mode (U8), seconds, steps, metres (U32 each) and kcal (U16).
    Sport,
    /// Start UTC, steps, metres (U32 each), and kcal (U16).
    Activity,
    /// Start UTC, steps, metres (U32 each), and kcal (U16) for a daily total.
    Daily,
    /// Independently qualified surface temperature with acquisition context and source identity.
    #[cfg(feature = "skin-history")]
    SkinTemperature = 11,
}

impl HistoryKind {
    /// Byte length of one complete record excluding its external record number.
    #[must_use]
    pub const fn record_len(self) -> usize {
        match self {
            Self::HeartRate | Self::Glucose | Self::Hrv => 6,
            Self::BloodPressure => 10,
            Self::Oxygen => 8,
            Self::Stress => 5,
            Self::Sleep => 9,
            Self::Sport => 19,
            #[cfg(feature = "skin-history")]
            Self::SkinTemperature => 19,
            Self::Activity | Self::Daily => 14,
        }
    }
}

impl HistoryKind {
    fn valid_content(self, content: &[u8]) -> bool {
        if content.len() != self.record_len() {
            return false;
        }
        match self {
            Self::HeartRate
            | Self::Glucose
            | Self::BloodPressure
            | Self::Oxygen
            | Self::Stress
            | Self::Hrv => crate::business::valid_value(self as u8, &content[4..]),
            Self::Sleep => {
                let Ok((start, end)) = pair(&content[..8]) else {
                    return false;
                };
                end > start && (1..=5).contains(&content[8])
            }
            Self::Sport | Self::Activity | Self::Daily => true,
            #[cfg(feature = "skin-history")]
            Self::SkinTemperature => skin::Observation::parse(content).is_ok(),
        }
    }
}

impl TryFrom<u8> for HistoryKind {
    type Error = Status;
    fn try_from(value: u8) -> Result<Self, Status> {
        match value {
            1 => Ok(Self::HeartRate),
            2 => Ok(Self::Glucose),
            3 => Ok(Self::BloodPressure),
            4 => Ok(Self::Oxygen),
            5 => Ok(Self::Stress),
            6 => Ok(Self::Hrv),
            7 => Ok(Self::Sleep),
            8 => Ok(Self::Sport),
            9 => Ok(Self::Activity),
            10 => Ok(Self::Daily),
            #[cfg(feature = "skin-history")]
            11 => Ok(Self::SkinTemperature),
            _ => Err(Status::Format),
        }
    }
}

/// The start UTC is inclusive, end UTC exclusive. Two zeroes select all times.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistoryQuery {
    /// Requested content type.
    pub kind: HistoryKind,
    /// First included UTC second.
    pub start: u32,
    /// First excluded UTC second.
    pub end: u32,
}
impl HistoryQuery {
    fn valid(self) -> bool {
        (self.start == 0 && self.end == 0) || self.start < self.end
    }
    /// Whether a record's start UTC belongs to this window.
    #[must_use]
    pub const fn contains(self, utc: u32) -> bool {
        (self.start == 0 && self.end == 0) || (self.start <= utc && utc < self.end)
    }
}
impl fmt::Debug for HistoryQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryQuery").finish_non_exhaustive()
    }
}

/// Atomic metadata for one query. An empty view has both high and count zero.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistorySnapshot {
    /// Persistent device generation.
    pub generation: u32,
    /// Highest matching record number when this view was opened.
    pub high: u32,
    /// Number of distinct matching records when this view was opened.
    pub count: u32,
}
impl HistorySnapshot {
    fn valid(self) -> bool {
        (self.high == 0) == (self.count == 0) && self.count <= self.high
    }
}
impl fmt::Debug for HistorySnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistorySnapshot").finish_non_exhaustive()
    }
}

/// One completed immutable record. Content is already in the specified
/// little-endian wire layout, beginning with its UTC timestamp.
#[derive(Clone, Copy)]
pub struct HistoryRecord {
    id: u32,
    kind: HistoryKind,
    bytes: [u8; 19],
}
impl HistoryRecord {
    /// Constructs a record from its full encoded content and nonzero number.
    ///
    /// # Errors
    /// Returns Format for a zero number, a bad length, an invalid metric value
    /// or an unfinished or invalid sleep segment.
    pub fn new(id: u32, kind: HistoryKind, content: &[u8]) -> Result<Self, Status> {
        if id == 0 || !kind.valid_content(content) {
            return Err(Status::Format);
        }
        let mut bytes = [0; 19];
        bytes[..content.len()].copy_from_slice(content);
        Ok(Self { id, kind, bytes })
    }
    /// The record number within this generation.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }
    /// Complete encoded content, without number or transport overhead.
    #[must_use]
    pub fn content(&self) -> &[u8] {
        &self.bytes[..self.kind.record_len()]
    }
    /// Start UTC read from the immutable record.
    #[must_use]
    pub fn utc(&self) -> u32 {
        u32::from_le_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]])
    }
}
impl fmt::Debug for HistoryRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryRecord").finish_non_exhaustive()
    }
}

/// Product-side access to immutable history. Default methods report missing storage.
/// Implementations must change the persistent generation on factory reset or ID wrap.
/// Record numbers increase within a generation and may have gaps.
pub trait HistoryBackend {
    /// Reads generation, last matching ID and count from one consistent view.
    ///
    /// # Errors
    /// Returns Unsupported when the device cannot serve this query, or a storage error.
    fn open(&mut self, _query: HistoryQuery) -> Result<HistorySnapshot, Status> {
        Err(Status::Unsupported)
    }
    /// Finds the very first surviving matching record with after < ID <= high.
    /// Check the expected generation atomically with this read. Return Expired
    /// if it changed or the backend knows the requested data was lost.
    ///
    /// # Errors
    /// Returns Expired for a lost generation or record, or a storage error.
    fn next(
        &mut self,
        _query: HistoryQuery,
        _generation: u32,
        _after: u32,
        _high: u32,
    ) -> Result<Option<HistoryRecord>, Status> {
        Err(Status::Unsupported)
    }
    /// Current generation. Stores with an inexpensive generation register can
    /// override this check, also made immediately before a queued batch is sent.
    ///
    /// # Errors
    /// Propagates storage and unsupported-query errors.
    fn generation(&mut self, query: HistoryQuery) -> Result<u32, Status> {
        self.open(query).map(|view| view.generation)
    }
    /// Products may opt out of group 04 batch transfers.
    fn supports_batch(&self) -> bool {
        true
    }
}

/// Effective, live BLE transport properties supplied by the authenticated dispatcher.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HistoryLink {
    pub authenticated: bool,
    pub subscribed: bool,
    pub att_mtu: u16,
    /// The smaller maximum characteristic value supported by the two implementations.
    pub implementation_limit: u16,
}

impl HistoryLink {
    fn capacity(self) -> Result<usize, Status> {
        if !self.subscribed {
            return Err(Status::Unavailable);
        }
        let n = self
            .att_mtu
            .saturating_sub(3)
            .min(self.implementation_limit)
            .min(244);
        if n < 20 {
            return Err(Status::Unavailable);
        }
        Ok(usize::from(n))
    }
}

#[derive(Clone, Copy)]
struct View {
    query: HistoryQuery,
    snapshot: HistorySnapshot,
}
impl View {
    fn next(
        self,
        backend: &mut impl HistoryBackend,
        after: u32,
        high: u32,
    ) -> Result<Option<HistoryRecord>, Status> {
        let record = backend.next(self.query, self.snapshot.generation, after, high)?;
        if let Some(r) = record
            && (r.id <= after
                || r.id > high
                || r.kind != self.query.kind
                || !self.query.contains(r.utc()))
        {
            return Err(Status::Unavailable);
        }
        Ok(record)
    }
    fn exact(self, backend: &mut impl HistoryBackend, id: u32) -> Result<HistoryRecord, Status> {
        // Only nonzero numbers obtained through next() can become a selection.
        self.next(backend, id - 1, id)?.ok_or(Status::Expired)
    }
    fn check_generation(self, backend: &mut impl HistoryBackend) -> Result<(), Status> {
        if backend.generation(self.query)? != self.snapshot.generation {
            return Err(Status::Expired);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Pending {
    Idle,
    Fragment {
        id: u32,
        offset: u16,
    },
    Batch {
        after: u32,
        high: u32,
        count: u8,
        last: u32,
        len: u8,
    },
}

/// One connection's selection and queued data. Drop or replace on disconnect.
pub struct HistorySession {
    view: Option<View>,
    selected: Option<u32>,
    pending: Pending,
    batch: [u8; 244],
}
impl fmt::Debug for HistorySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistorySession").finish_non_exhaustive()
    }
}
impl HistorySession {
    /// Starts with no selected view or queued health data.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            view: None,
            selected: None,
            pending: Pending::Idle,
            batch: [0; 244],
        }
    }

    /// Discards any unsubmitted notification, including bytes from a prior batch.
    pub(crate) fn cancel_transfer(&mut self) {
        self.pending = Pending::Idle;
        self.batch.fill(0);
    }

    fn guard(&mut self, link: HistoryLink) -> Result<(), Status> {
        if !link.authenticated {
            *self = Self::new();
            return Err(Status::Unauthenticated);
        }
        if !link.subscribed {
            self.cancel_transfer();
        }
        Ok(())
    }

    /// Dispatch one authenticated group 04 request. The returned length covers
    /// only successful command data. Enqueue its control reply before `send_next`.
    pub(crate) fn handle(
        &mut self,
        backend: &mut impl HistoryBackend,
        link: HistoryLink,
        opcode: u8,
        args: &[u8],
        out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        self.guard(link)?;
        let result = self.command(backend, link, opcode, args, out);
        if opcode != 1 && matches!(result, Err(Status::Expired)) {
            // Keep the selection so a reread can report the lost record as 07.
            self.cancel_transfer();
        }
        result
    }

    fn command(
        &mut self,
        backend: &mut impl HistoryBackend,
        link: HistoryLink,
        opcode: u8,
        args: &[u8],
        out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        match opcode {
            1 => {
                let (&kind, times) = args.split_first().ok_or(Status::Format)?;
                let (start, end) = pair(times)?;
                let query = HistoryQuery {
                    kind: kind.try_into()?,
                    start,
                    end,
                };
                if !query.valid() {
                    return Err(Status::Format);
                }
                let snapshot = backend.open(query)?;
                if !snapshot.valid() {
                    return Err(Status::Unavailable);
                }
                // Replace the old view and its queued data together.
                *self = Self {
                    view: Some(View { query, snapshot }),
                    ..Self::new()
                };
                out[..4].copy_from_slice(&snapshot.generation.to_le_bytes());
                out[4..8].copy_from_slice(&snapshot.high.to_le_bytes());
                out[8..12].copy_from_slice(&snapshot.count.to_le_bytes());
                Ok(12)
            }
            2 | 4 => {
                let (args, limit) = if opcode == 2 {
                    (args, None)
                } else {
                    let (&value, cursor) = args.split_last().ok_or(Status::Format)?;
                    if !(20..=244).contains(&value) {
                        return Err(Status::Format);
                    }
                    (cursor, Some(value))
                };
                let (after, high) = pair(args)?;
                let view = self.view.ok_or(Status::Conflict)?;
                if after > high {
                    return Err(Status::Conflict);
                }
                view.check_generation(backend)?;
                // A reconnect can carry an older (smaller) high within this generation.
                if high > view.snapshot.high {
                    return Err(Status::Expired);
                }
                if let Some(limit) = limit {
                    if !backend.supports_batch() {
                        return Err(Status::Unsupported);
                    }
                    let capacity = link.capacity()?.min(usize::from(limit));
                    self.batch_request(backend, view, after, high, capacity, out)
                } else {
                    if !matches!(self.pending, Pending::Idle) {
                        return Err(Status::Conflict);
                    }
                    let record = view.next(backend, after, high)?;
                    self.selected = record.map(|r| r.id);
                    let len = u16::try_from(record.map_or(0, |r| r.content().len()))
                        .map_err(|_| Status::Format)?;
                    out[..4].copy_from_slice(&self.selected.unwrap_or(0).to_le_bytes());
                    out[4..6].copy_from_slice(&len.to_le_bytes());
                    Ok(6)
                }
            }
            3 => {
                let (number, offset) = args.split_first_chunk::<4>().ok_or(Status::Format)?;
                let id = u32::from_le_bytes(*number);
                let offset = u16::from_le_bytes(offset.try_into().map_err(|_| Status::Format)?);
                let view = self.view.ok_or(Status::Conflict)?;
                link.capacity()?;
                if self.selected != Some(id)
                    || matches!(self.pending, Pending::Batch { .. })
                    || usize::from(offset) >= view.query.kind.record_len()
                {
                    return Err(Status::Conflict);
                }
                view.exact(backend, id)?;
                self.pending = Pending::Fragment { id, offset };
                Ok(0)
            }
            _ => Err(Status::Unsupported),
        }
    }

    fn batch_request(
        &mut self,
        backend: &mut impl HistoryBackend,
        view: View,
        after: u32,
        high: u32,
        capacity: usize,
        out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        let stride = 4 + view.query.kind.record_len();
        match self.pending {
            Pending::Fragment { .. } => return Err(Status::Conflict),
            Pending::Batch {
                after: old_after,
                high: old_high,
                ..
            } if (after, high) != (old_after, old_high) => return Err(Status::Conflict),
            _ => (),
        }
        if capacity < 5 + 2 * stride {
            // Permit immediate fallback to the single-record path at the same cursor.
            self.cancel_transfer();
            return Err(Status::Unsupported);
        }
        if let Pending::Batch {
            count, last, len, ..
        } = self.pending
            && usize::from(len) <= capacity
        {
            return Ok(batch_ack(count, last, out));
        }
        self.cancel_transfer();
        self.selected = None;
        let mut n = 0u8;
        let mut last = after;
        let mut end = 4;
        while end + stride < capacity && last < high {
            let Some(record) = view.next(backend, last, high)? else {
                break;
            };
            self.batch[end..end + 4].copy_from_slice(&record.id.to_le_bytes());
            self.batch[end + 4..end + stride].copy_from_slice(record.content());
            end += stride;
            n += 1;
            last = record.id;
        }
        if n == 0 {
            return Ok(batch_ack(0, 0, out));
        }
        self.batch[..4].copy_from_slice(&[4, 0x82, view.query.kind as u8, n]);
        self.batch[end] = crate::crc8(&self.batch[..end]);
        self.pending = Pending::Batch {
            after,
            high,
            count: n,
            last,
            len: u8::try_from(end + 1).map_err(|_| Status::Format)?,
        };
        Ok(batch_ack(n, last, out))
    }

    /// Submits at most one data notification after the corresponding control
    /// response was enqueued. Advance the offset only after the transport accepts
    /// the entire value. A retryable transport error retains the same event.
    pub(crate) fn send_next(
        &mut self,
        backend: &mut impl HistoryBackend,
        link: HistoryLink,
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<bool, Status> {
        self.guard(link)?;
        let capacity = link.capacity()?;
        let Some(view) = self.view else {
            return Ok(false);
        };
        match self.pending {
            Pending::Idle => Ok(false),
            Pending::Fragment { id, offset } => {
                let record = match view.exact(backend, id) {
                    Err(Status::Expired) => {
                        self.cancel_transfer();
                        return Err(Status::Expired);
                    }
                    other => other?,
                };
                let start = usize::from(offset);
                let content = record.content();
                let end = content.len().min(start + capacity - 9);
                // The longest content defined in revision 2 is 19 bytes.
                let mut frame = [0; 28];
                frame[..2].copy_from_slice(&[4, 0x81]);
                frame[2..6].copy_from_slice(&id.to_le_bytes());
                frame[6..8].copy_from_slice(&offset.to_le_bytes());
                frame[8..8 + end - start].copy_from_slice(&content[start..end]);
                let crc_at = 8 + end - start;
                frame[crc_at] = crate::crc8(&frame[..crc_at]);
                send(&frame[..=crc_at])?;
                self.pending = if end == content.len() {
                    Pending::Idle
                } else {
                    Pending::Fragment {
                        id,
                        offset: u16::try_from(end).map_err(|_| Status::Format)?,
                    }
                };
                Ok(true)
            }
            Pending::Batch { len, .. } => {
                if let Err(error) = view.check_generation(backend) {
                    if matches!(error, Status::Expired) {
                        self.cancel_transfer();
                    }
                    return Err(error);
                }
                let len = usize::from(len);
                if len > capacity {
                    self.cancel_transfer();
                    return Err(Status::Unsupported);
                }
                send(&self.batch[..len])?;
                self.cancel_transfer();
                Ok(true)
            }
        }
    }
}
impl Default for HistorySession {
    fn default() -> Self {
        Self::new()
    }
}

fn pair(args: &[u8]) -> Result<(u32, u32), Status> {
    let (first, last) = args.split_first_chunk::<4>().ok_or(Status::Format)?;
    Ok((
        u32::from_le_bytes(*first),
        u32::from_le_bytes(last.try_into().map_err(|_| Status::Format)?),
    ))
}

fn batch_ack(count: u8, last: u32, out: &mut [u8; 16]) -> usize {
    out[0] = count;
    out[1..5].copy_from_slice(&last.to_le_bytes());
    5
}

#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;
