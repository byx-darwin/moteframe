//! App-side state machine for group 04. One instance owns one synchronization pass.
//! Persist each pass and its outcome separately. A later rescan can reuse durable
//! records by identity while retaining the original pass's recorded gap.
use super::{HistoryQuery, HistorySnapshot};
use crate::{Frame, Status};
use core::fmt;

/// Durable per-pass progress. Save the initial checkpoint even if no records exist.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    /// Stable six-byte device identity.
    pub device: [u8; 6],
    /// The original type and UTC window.
    pub query: HistoryQuery,
    /// The original generation, high number and count.
    pub original: HistorySnapshot,
    /// Last fully committed number (zero before the first commit).
    pub cursor: u32,
    /// Distinct complete numbers committed in this pass, including earlier connections.
    pub stored: u32,
}
impl fmt::Debug for Checkpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Checkpoint").finish_non_exhaustive()
    }
}

/// Progress reported to the App.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Further records or an EOF response are needed.
    Active,
    /// The original count was recovered within this generation.
    Complete,
    /// A gap or generation change prevents completing the original pass.
    Partial,
}

/// Consume verified records and the cursor update in one transaction.
pub trait HistorySink {
    /// Upsert each complete (device, generation, kind, number) once, track
    /// membership in this pass, and persist the new checkpoint atomically.
    /// The old checkpoint is the expected transaction precondition. An exact
    /// replay of a commit that already succeeded must return success.
    ///
    /// # Errors
    /// Return a storage error if the complete transaction could not commit.
    fn commit(
        &mut self,
        previous: Checkpoint,
        next: Checkpoint,
        records: Records<'_>,
    ) -> Result<(), Status>;
}

/// Borrowed, validated (number, full content) pairs from one atomic commit.
#[derive(Clone)]
pub struct Records<'a> {
    bytes: &'a [u8],
    stride: usize,
}
impl fmt::Debug for Records<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Records").finish_non_exhaustive()
    }
}
impl<'a> Iterator for Records<'a> {
    type Item = (u32, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let (one, rest) = self.bytes.split_at_checked(self.stride)?;
        let (id, content) = one.split_first_chunk::<4>()?;
        self.bytes = rest;
        Some((u32::from_le_bytes(*id), content))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Ready,
    WaitSelect,
    WaitRead,
    WaitBatch,
    Fragments,
    Batch,
}
#[derive(Default)]
struct Fragment {
    number: u32,
    content: [u8; 19],
    received: u32,
    retries: u8,
    restarts: u8,
}
impl Fragment {
    fn gap(&self) -> usize {
        self.received.trailing_ones() as usize
    }
}
#[derive(Default)]
struct Batch {
    cap: u8,
    count: u8,
    last: u32,
    retries: u8,
}

/// Stateful, allocation-free receiver. Reopen the original query after each reconnection.
pub struct HistoryClient {
    checkpoint: Checkpoint,
    progress: Progress,
    stage: Stage,
    fragment: Fragment,
    batch: Batch,
    since: u64,
    value_limit: Option<u8>,
}
impl fmt::Debug for HistoryClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryClient")
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}
impl HistoryClient {
    /// Encode the request to open the requested type and UTC window.
    ///
    /// # Errors
    /// An invalid window returns Format.
    pub fn open(query: HistoryQuery) -> Result<Frame, Status> {
        validate_query(query)?;
        let mut args = [0; 9];
        args[0] = query.kind as u8;
        args[1..5].copy_from_slice(&query.start.to_le_bytes());
        args[5..9].copy_from_slice(&query.end.to_le_bytes());
        Frame::new(4, 1, &args)
    }

    /// Decode a full group 04 open response, including CRC and status.
    ///
    /// # Errors
    /// Returns Format for malformed metadata or the device's failure status.
    pub fn opened(value: &[u8]) -> Result<HistorySnapshot, Status> {
        let Some((4, 1, reply)) = Frame::decode(value) else {
            return Err(Status::Format);
        };
        let data = success_data(reply)?;
        let (generation, fields) = data.split_first_chunk::<4>().ok_or(Status::Format)?;
        let (high, count) = super::pair(fields)?;
        let snapshot = HistorySnapshot {
            generation: u32::from_le_bytes(*generation),
            high,
            count,
        };
        validate_snapshot(snapshot)?;
        Ok(snapshot)
    }

    /// Start a fresh pass using the first atomic open response.
    ///
    /// # Errors
    /// Malformed query parameters or snapshot metadata return Format.
    pub fn start(
        device: [u8; 6],
        query: HistoryQuery,
        snapshot: HistorySnapshot,
    ) -> Result<Self, Status> {
        let checkpoint = Checkpoint {
            device,
            query,
            original: snapshot,
            cursor: 0,
            stored: 0,
        };
        Self::resume(checkpoint, device, query, snapshot)
    }

    /// Reconnect using the persisted pass, the peer's actual identity and the
    /// newly opened query. Retain the old high and count. Changed generations
    /// return a partial pass and leave the caller's durable records intact.
    ///
    /// # Errors
    /// A wrong device or window returns Conflict. Invalid metadata returns Format.
    pub fn resume(
        prior: Checkpoint,
        device: [u8; 6],
        query: HistoryQuery,
        snapshot: HistorySnapshot,
    ) -> Result<Self, Status> {
        if prior.device != device || prior.query != query {
            return Err(Status::Conflict);
        }
        validate_query(query)?;
        validate_snapshot(prior.original)?;
        validate_snapshot(snapshot)?;
        if prior.cursor > prior.original.high
            || prior.stored > prior.original.count
            || prior.stored > prior.cursor
            || ((prior.stored == 0) != (prior.cursor == 0))
        {
            return Err(Status::Format);
        }
        let progress = if snapshot.generation != prior.original.generation {
            Progress::Partial
        } else if prior.original.count == 0 {
            Progress::Complete
        } else {
            Progress::Active
        };
        Ok(Self {
            checkpoint: prior,
            progress,
            stage: Stage::Ready,
            fragment: Fragment::default(),
            batch: Batch::default(),
            since: 0,
            value_limit: None,
        })
    }

    /// Last complete atomic commit, suitable for persisted resumption.
    #[must_use]
    pub const fn checkpoint(&self) -> Checkpoint {
        self.checkpoint
    }
    /// Completion is judged against the original generation and unique count.
    #[must_use]
    pub const fn progress(&self) -> Progress {
        self.progress
    }

    /// Update the effective data value size from the live ATT MTU minus three
    /// and both implementation limits. Single reads default to 20 bytes until a
    /// limit is supplied. Batch requests may further lower this ceiling.
    ///
    /// # Errors
    /// Returns Format outside the supported 20–244 byte range.
    pub fn set_value_limit(&mut self, limit: u8) -> Result<(), Status> {
        if !(20..=244).contains(&limit) {
            return Err(Status::Format);
        }
        self.value_limit = Some(limit);
        Ok(())
    }

    /// Select the first record after the committed cursor or request a batch.
    /// Pass the effective GATT value limit as Some(20..=244) to request a batch.
    ///
    /// # Errors
    /// Format indicates an invalid limit; Conflict indicates a pending request or an ended pass.
    pub fn request(&mut self, capacity: Option<u8>) -> Result<Frame, Status> {
        if self.progress != Progress::Active || self.stage != Stage::Ready {
            return Err(Status::Conflict);
        }
        if capacity.is_some_and(|cap| !(20..=244).contains(&cap)) {
            return Err(Status::Format);
        }
        let capacity = capacity.map(|cap| cap.min(self.value_limit.unwrap_or(cap)));
        if let Some(cap) = capacity {
            self.batch = Batch {
                cap,
                ..Batch::default()
            };
            self.stage = Stage::WaitBatch;
        } else {
            self.stage = Stage::WaitSelect;
        }
        self.cursor_request(capacity)
    }

    fn cursor_request(&self, capacity: Option<u8>) -> Result<Frame, Status> {
        let mut args = [0; 9];
        args[..4].copy_from_slice(&self.checkpoint.cursor.to_le_bytes());
        args[4..8].copy_from_slice(&self.checkpoint.original.high.to_le_bytes());
        if let Some(cap) = capacity {
            args[8] = cap;
            Frame::new(4, 4, &args)
        } else {
            Frame::new(4, 2, &args[..8])
        }
    }

    fn read_from_gap(&mut self) -> Result<Frame, Status> {
        let mut args = [0; 6];
        args[..4].copy_from_slice(&self.fragment.number.to_le_bytes());
        let offset = u16::try_from(self.fragment.gap()).map_err(|_| Status::Format)?;
        args[4..].copy_from_slice(&offset.to_le_bytes());
        self.stage = Stage::WaitRead;
        Frame::new(4, 3, &args)
    }

    fn finish(&mut self, progress: Progress) {
        self.stage = Stage::Ready;
        self.progress = progress;
        self.fragment = Fragment::default();
        self.batch = Batch::default();
    }
    fn eof(&mut self) {
        self.finish(
            if self.checkpoint.stored == self.checkpoint.original.count {
                Progress::Complete
            } else {
                Progress::Partial
            },
        );
    }

    /// Accept a control reply. Send any returned request on the control characteristic.
    /// A batch Unsupported reply falls back at the same cursor. An expired record
    /// or generation marks the pass partial. Unrelated replies and bad CRCs are ignored.
    ///
    /// # Errors
    /// A remote refusal ends that control transaction. For Unavailable (04),
    /// call `request` after backoff to retry from the last committed cursor.
    /// Returns malformed-response or remote errors. Lost control replies use
    /// ordinary reconnect and reauthentication, followed by reopening the query.
    pub fn reply(&mut self, now_ms: u64, value: &[u8]) -> Result<Option<Frame>, Status> {
        let expected = match self.stage {
            Stage::WaitSelect => 2,
            Stage::WaitRead => 3,
            Stage::WaitBatch => 4,
            _ => return Ok(None),
        };
        let Some((4, op, raw)) = Frame::decode(value) else {
            return Ok(None);
        };
        if op != expected {
            return Ok(None);
        }
        let payload = match success_data(raw) {
            Ok(payload) => payload,
            Err(Status::Expired) => {
                self.finish(Progress::Partial);
                return Ok(None);
            }
            Err(Status::Unsupported) if op == 4 => {
                self.stage = Stage::Ready;
                return self.request(None).map(Some);
            }
            Err(error) => {
                self.stage = Stage::Ready;
                return Err(error);
            }
        };
        match op {
            2 => {
                let (number, size) = payload.split_first_chunk::<4>().ok_or(Status::Format)?;
                let number = u32::from_le_bytes(*number);
                let size = u16::from_le_bytes(size.try_into().map_err(|_| Status::Format)?);
                if number == 0 && size == 0 {
                    self.eof();
                    return Ok(None);
                }
                if number <= self.checkpoint.cursor
                    || number > self.checkpoint.original.high
                    || usize::from(size) != self.checkpoint.query.kind.record_len()
                {
                    return Err(Status::Format);
                }
                self.fragment = Fragment {
                    number,
                    ..Fragment::default()
                };
                self.read_from_gap().map(Some)
            }
            3 => {
                if !payload.is_empty() {
                    return Err(Status::Format);
                }
                self.since = now_ms;
                self.stage = Stage::Fragments;
                Ok(None)
            }
            _ => {
                let (&count, last) = payload.split_first().ok_or(Status::Format)?;
                let last = u32::from_le_bytes(last.try_into().map_err(|_| Status::Format)?);
                let stride = 4 + self.checkpoint.query.kind.record_len();
                let capacity = usize::from(self.batch.cap);
                // The device must return Unsupported below the two-record
                // threshold, even at EOF. Keep waiting for a valid reply.
                if 5 + 2 * stride > capacity {
                    return Err(Status::Format);
                }
                if count == 0 && last == 0 {
                    self.eof();
                    return Ok(None);
                }
                if count == 0
                    || last <= self.checkpoint.cursor
                    || last > self.checkpoint.original.high
                    || u32::from(count) > last - self.checkpoint.cursor
                    || 5 + usize::from(count) * stride > capacity
                {
                    return Err(Status::Format);
                }
                self.batch.count = count;
                self.batch.last = last;
                self.since = now_ms;
                self.stage = Stage::Batch;
                Ok(None)
            }
        }
    }

    fn commit(
        &mut self,
        sink: &mut impl HistorySink,
        bytes: &[u8],
        count: u8,
        last: u32,
    ) -> Result<(), Status> {
        let previous = self.checkpoint;
        let Some(stored) = previous
            .stored
            .checked_add(u32::from(count))
            .filter(|&n| n <= previous.original.count)
        else {
            self.finish(Progress::Partial);
            return Err(Status::Conflict);
        };
        let next = Checkpoint {
            cursor: last,
            stored,
            ..previous
        };
        let records = Records {
            bytes,
            stride: 4 + previous.query.kind.record_len(),
        };
        self.stage = Stage::Ready;
        sink.commit(previous, next, records)?;
        self.checkpoint = next;
        Ok(())
    }

    /// Receive one whole data-characteristic value. Only an entirely verified
    /// record or batch reaches the sink. A conflicting fragment may yield a
    /// bounded full-record reread. Repeat delivery does not advance the cursor.
    ///
    /// # Errors
    /// Propagates atomic persistence errors. The last complete checkpoint survives;
    /// the caller can request the same range again.
    pub fn data(
        &mut self,
        now_ms: u64,
        value: &[u8],
        sink: &mut impl HistorySink,
    ) -> Result<Option<Frame>, Status> {
        let Some((&checksum, frame)) = value.split_last() else {
            return Ok(None);
        };
        let limit = self.value_limit.unwrap_or(self.batch.cap.max(20));
        if value.len() > usize::from(limit)
            || frame.len() < 2
            || frame[0] != 4
            || crate::crc8(frame) != checksum
        {
            return Ok(None);
        }
        match (self.stage, frame[1]) {
            (Stage::Fragments, 0x81) => self.fragment_data(now_ms, &frame[2..], sink),
            (Stage::Batch, 0x82) => {
                self.batch_data(&frame[2..], sink)?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    fn restart_record(&mut self) -> Result<Option<Frame>, Status> {
        let same_gap = self.fragment.gap() == 0;
        if self.fragment.restarts == 2 || (same_gap && self.fragment.retries == 2) {
            self.finish(Progress::Partial);
            return Ok(None);
        }
        self.fragment.restarts += 1;
        self.fragment.received = 0;
        self.fragment.retries = if same_gap {
            self.fragment.retries + 1
        } else {
            1
        };
        self.read_from_gap().map(Some)
    }

    fn fragment_data(
        &mut self,
        now_ms: u64,
        data: &[u8],
        sink: &mut impl HistorySink,
    ) -> Result<Option<Frame>, Status> {
        let Some((id, rest)) = data.split_first_chunk::<4>() else {
            return Ok(None);
        };
        if u32::from_le_bytes(*id) != self.fragment.number {
            return Ok(None);
        }
        let Some((offset, bytes)) = rest.split_first_chunk::<2>() else {
            return self.restart_record();
        };
        let start = usize::from(u16::from_le_bytes(*offset));
        let len = self.checkpoint.query.kind.record_len();
        if bytes.is_empty() || start.checked_add(bytes.len()).is_none_or(|end| end > len) {
            return self.restart_record();
        }
        let old_mask = self.fragment.received;
        let old_gap = self.fragment.gap();
        for (i, &byte) in (start..).zip(bytes) {
            let bit = 1 << i;
            if self.fragment.received & bit != 0 && self.fragment.content[i] != byte {
                return self.restart_record();
            }
            self.fragment.content[i] = byte;
            self.fragment.received |= bit;
        }
        if self.fragment.received == old_mask {
            return Ok(None);
        }
        self.since = now_ms;
        if self.fragment.gap() != old_gap {
            self.fragment.retries = 0;
        }
        if self.fragment.gap() == len {
            let mut record = [0; 23];
            record[..4].copy_from_slice(id);
            record[4..4 + len].copy_from_slice(&self.fragment.content[..len]);
            if !record_in_query(self.checkpoint.query, &record[4..4 + len]) {
                return self.restart_record();
            }
            self.commit(sink, &record[..4 + len], 1, self.fragment.number)?;
        }
        Ok(None)
    }

    fn batch_data(&mut self, data: &[u8], sink: &mut impl HistorySink) -> Result<(), Status> {
        let Some((header, records)) = data.split_first_chunk::<2>() else {
            return Ok(());
        };
        let query = self.checkpoint.query;
        let stride = 4 + query.kind.record_len();
        let count = self.batch.count;
        if header != &[query.kind as u8, count] || records.len() != usize::from(count) * stride {
            return Ok(());
        }
        let mut last = self.checkpoint.cursor;
        for (id, content) in (Records {
            bytes: records,
            stride,
        }) {
            if id <= last || id > self.checkpoint.original.high || !record_in_query(query, content)
            {
                return Ok(());
            }
            last = id;
        }
        if last == self.batch.last {
            self.commit(sink, records, count, last)?;
        }
        Ok(())
    }

    /// Poll against a monotonic millisecond clock after a successful data request
    /// reply. Five seconds without new valid bytes retries the same gap or cursor.
    /// Clock regression expires the current wait, just like a control request.
    /// A third timeout ends the pass as partial.
    ///
    /// # Errors
    /// Returns Format if a retry request cannot be represented.
    pub fn timeout(&mut self, now_ms: u64) -> Result<Option<Frame>, Status> {
        if now_ms
            .checked_sub(self.since)
            .is_some_and(|elapsed| elapsed < 5000)
        {
            return Ok(None);
        }
        match self.stage {
            Stage::Fragments if self.fragment.retries < 2 => {
                self.fragment.retries += 1;
                self.read_from_gap().map(Some)
            }
            Stage::Batch if self.batch.retries < 2 => {
                self.batch.retries += 1;
                self.stage = Stage::WaitBatch;
                self.cursor_request(Some(self.batch.cap)).map(Some)
            }
            Stage::Fragments | Stage::Batch => {
                self.finish(Progress::Partial);
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}
fn record_in_query(query: HistoryQuery, content: &[u8]) -> bool {
    query.kind.valid_content(content)
        && content
            .first_chunk::<4>()
            .is_some_and(|utc| query.contains(u32::from_le_bytes(*utc)))
}
fn validate_query(query: HistoryQuery) -> Result<(), Status> {
    query.valid().then_some(()).ok_or(Status::Format)
}
fn validate_snapshot(view: HistorySnapshot) -> Result<(), Status> {
    view.valid().then_some(()).ok_or(Status::Format)
}
fn success_data(raw: &[u8]) -> Result<&[u8], Status> {
    let (&status, payload) = raw.split_first().ok_or(Status::Format)?;
    if status == 0 {
        return Ok(payload);
    }
    if !payload.is_empty() {
        return Err(Status::Format);
    }
    Err(Status::from_wire(status).unwrap_or(Status::Format))
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
