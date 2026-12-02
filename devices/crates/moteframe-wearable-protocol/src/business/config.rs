//! An individual RAM setting and its serialized, readback-verified durable copy.
use super::{ConfigOp, Status};

/// New writes replace the live value immediately. Service one save at a time
/// under the same product-side lock used to change or verify this item.
pub struct ConfigSlot<const N: usize> {
    current: [u8; N],
    durable: Option<[u8; N]>,
    dirty: bool,
    failed: bool,
    inflight: Option<(u64, [u8; N])>,
    sequence: u64,
}
impl<const N: usize> ConfigSlot<N> {
    /// Supply only a durable value actually read from storage at boot.
    #[must_use]
    pub const fn new(current: [u8; N], durable: Option<[u8; N]>) -> Self {
        Self {
            current,
            durable,
            dirty: false,
            failed: false,
            inflight: None,
            sequence: 0,
        }
    }
    /// Replace the current value and queue a durable write, even during an older commit.
    pub fn write(&mut self, value: [u8; N]) {
        self.current = value;
        self.dirty = true;
        self.failed = false;
    }
    /// Compare RAM against the last matching durable readback.
    ///
    /// # Errors
    /// Reports an in-progress write, missing durable value or failed readback.
    pub fn verify(&self) -> Result<[u8; N], Status> {
        if self.inflight.is_some() || self.dirty && !self.failed {
            return Err(Status::Unavailable);
        }
        if self.failed {
            return Err(Status::SaveFailed);
        }
        let saved = self.durable.ok_or(Status::NoData)?;
        if saved != self.current {
            return Err(Status::Unavailable);
        }
        Ok(saved)
    }
    /// Returns an opaque ticket and the exact snapshot to write. Later writes
    /// stay queued while the product driver commits and reads back this one.
    pub fn begin_save(&mut self) -> Option<(u64, [u8; N])> {
        if !self.dirty || self.inflight.is_some() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        let job = (self.sequence, self.current);
        self.inflight = Some(job);
        self.dirty = false;
        self.failed = false;
        Some(job)
    }
    /// Pass None on I/O failure, otherwise the bytes read back from storage.
    ///
    /// # Errors
    /// Returns `Conflict` for a stale or unknown ticket.
    pub fn finish_save(&mut self, ticket: u64, readback: Option<[u8; N]>) -> Result<(), Status> {
        let (active, snapshot) = self.inflight.ok_or(Status::Conflict)?;
        if ticket != active {
            return Err(Status::Conflict);
        }
        self.inflight = None;
        if readback == Some(snapshot) {
            self.durable = Some(snapshot);
        } else if !self.dirty {
            self.failed = true;
            self.dirty = true;
        }
        Ok(())
    }
    /// Adapter for a `BusinessBackend` configuration item. The selector is added by the dispatcher.
    ///
    /// # Errors
    /// Returns a format error for the wrong value width, a storage status on verify, or a capacity error.
    pub fn apply(&mut self, op: ConfigOp<'_>, out: &mut [u8; 16]) -> Result<usize, Status> {
        if N > out.len() {
            return Err(Status::Unavailable);
        }
        let value = match op {
            ConfigOp::Read => self.current,
            ConfigOp::Write(value) => {
                self.write(value.try_into().map_err(|_| Status::Format)?);
                self.current
            }
            ConfigOp::Verify => self.verify()?,
        };
        out[..N].copy_from_slice(&value);
        Ok(N)
    }
}

impl<const N: usize> core::fmt::Debug for ConfigSlot<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ConfigSlot")
            .field("pending", &self.dirty)
            .field("failed", &self.failed)
            .field("saving", &self.inflight.is_some())
            .finish_non_exhaustive()
    }
}
