//! Bounded lifecycle for the FR8029DP's optional 2 MiB PSRAM.
//!
//! The Freqchip SDK v0.3.6 uses physical word zero and 16 read-capture taps in
//! `psram_init`. Both cold and retained initialization here reserve that word
//! permanently, select a passing midpoint, and verify it with a second pattern.
//! The board adapter supplies the QSPI operations, monotonic clock and DMA drain.
use core::{fmt, ops::Range};

#[cfg(any(target_arch = "arm", test))]
#[cfg_attr(target_arch = "arm", allow(unsafe_code))]
mod qspi1;
#[cfg(target_arch = "arm")]
pub use qspi1::{Hardware, HardwareError};

/// Physical PSRAM capacity, including its reserved calibration word.
pub const CAPACITY: usize = 2 * 1024 * 1024;
const WORD: usize = size_of::<u32>();
const PATTERN: [u8; WORD] = [0x5a; WORD];
const VERIFY_PATTERN: [u8; WORD] = [0x37, 0x9c, 0xe3, 0x41];
/// Bytes available to callers after the first aligned word.
pub const USABLE_BYTES: usize = CAPACITY - WORD;

/// Whether the board can establish that memory and the device's QPI mode survived sleep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retention {
    /// The board's power and sleep configuration preserved both.
    Confirmed,
    /// Power, data retention or command mode was lost or cannot be confirmed.
    UnknownOrLost,
}

/// Outcome returned to the caller after leaving sleep.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wake {
    /// User memory is accessible again and its contents have been retained.
    Retained,
    /// Access remains closed. Cold initialize, then rebuild any previous buffers.
    ContentsLost,
}

/// Individual nonblocking actions performed by the board's controller adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    /// Enable the controller clock without changing device mode or disturbing outstanding
    /// transfers, including on an already-enabled controller during recovery.
    EnableClock,
    /// Establish a known cold command interface once the bus is idle, including
    /// after an interrupted reset or QPI entry. Old contents may be discarded.
    PrepareCold,
    /// Issue the PSRAM reset-enable command in the cold command interface.
    ResetEnable,
    /// Issue the PSRAM reset command.
    Reset,
    /// Enter quad command mode.
    EnterQuad,
    /// Restore the QSPI controller's data access and timing configuration.
    ConfigureAccess,
    /// Select the QSPI read capture delay tap (0 through 15).
    SetReadDelay(u8),
    /// Gate the idle controller for sleep. The independent deadline clock must keep running.
    GateClock,
}

/// Single owner of the PSRAM controller, its mapping and all associated bus masters.
///
/// Each primitive must return promptly without a busy loop. The driver polls `idle`
/// between stages. A platform with DMA must prevent new external submissions during a
/// transition and include outstanding display transfers in `idle`.
pub trait Controller {
    /// Primitive failure reported by this backend.
    type Error;

    /// Read a monotonic tick counter independent of the PSRAM clock.
    fn now(&self) -> u64;
    /// Poll completion without waiting. This includes commands, recovery, mapping
    /// accesses, and each master's outstanding transactions.
    ///
    /// # Errors
    /// Report controller or bus errors encountered during completion.
    fn idle(&mut self) -> Result<bool, Self::Error>;
    /// Start a single action. All actions except clock gating may complete asynchronously.
    ///
    /// # Errors
    /// Report a failure to start the action or to synchronously gate the clock.
    fn issue(&mut self, action: Action) -> Result<(), Self::Error>;
    /// Start reading one to four bytes at a physical byte offset. The result
    /// becomes available after `idle` returns true. Use one uncached transaction
    /// for an aligned four-byte observation.
    ///
    /// # Errors
    /// Report failure to issue the read.
    fn begin_read(&mut self, offset: usize, len: usize) -> Result<(), Self::Error>;
    /// Return the completed read. Bytes beyond the requested length are ignored.
    ///
    /// # Errors
    /// Report a failed or unavailable result without waiting for the bus.
    fn read_result(&mut self) -> Result<[u8; WORD], Self::Error>;
    /// Write at most four bytes at a physical byte offset. An aligned four-byte
    /// access must issue one word write. Completion is observable through `idle`.
    /// An asynchronous implementation must copy the bytes into owned storage before
    /// returning and must never retain the input reference or use its address for DMA.
    ///
    /// # Errors
    /// Report a failure to issue the write.
    fn write(&mut self, offset: usize, input: &[u8]) -> Result<(), Self::Error>;
}

/// Absolute deadline and total poll allowance for one complete operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limit {
    deadline: u64,
    polls: u32,
}

impl Limit {
    /// Use the controller clock's tick units. Equality expires the deadline.
    /// The total poll count also bounds an operation when that clock stalls.
    #[must_use]
    pub const fn new(deadline: u64, polls: u32) -> Self {
        Self { deadline, polls }
    }
}

/// First failure observed by an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// The requested operation is incompatible with the current power/access state.
    Unavailable,
    /// The absolute deadline or shared poll allowance expired.
    Timeout,
    /// Read delay calibration found no stable passing tap.
    Calibration,
    /// A capacity probe read back an alias or corrupted probe word.
    ProbeMismatch,
    /// Byte range exceeds the selected buffer or usable memory.
    OutOfBounds,
    /// A controller operation failed.
    Controller(E),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Offline,
    Ready,
    Sleeping,
}

/// Owns the PSRAM lifecycle. A failed transfer or transition revokes access
/// until the caller explicitly cold initializes and rebuilds its data.
pub struct Psram<C> {
    io: C,
    state: State,
}

impl<C> fmt::Debug for Psram<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Psram")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Exclusive view into user memory. A transition needs exclusive ownership of
/// the same driver, so a view cannot be used across sleep or reinitialization.
///
/// ```compile_fail,E0499
/// use fr8029dp_chip::psram::{Controller, Error, Limit, Psram};
///
/// fn hold_across_sleep<C: Controller>(ram: &mut Psram<C>, limit: Limit) -> Result<(), Error<C::Error>> {
///     let mut view = ram.buffer(0..1)?;
///     ram.sleep(limit)?;
///     view.write(0, &[1], limit)
/// }
/// ```
pub struct Buffer<'a, C> {
    ram: &'a mut Psram<C>,
    range: Range<usize>,
}

impl<C> fmt::Debug for Buffer<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Buffer")
            .field("length", &self.range.len())
            .finish_non_exhaustive()
    }
}

impl Limit {
    fn check_time<C: Controller>(&self, io: &C) -> Result<(), Error<C::Error>> {
        if io.now() >= self.deadline {
            return Err(Error::Timeout);
        }
        Ok(())
    }

    fn check<C: Controller>(&self, io: &C) -> Result<(), Error<C::Error>> {
        if self.polls == 0 {
            return Err(Error::Timeout);
        }
        self.check_time(io)
    }

    fn wait_idle<C: Controller>(&mut self, io: &mut C) -> Result<(), Error<C::Error>> {
        loop {
            self.check(io)?;
            self.polls -= 1;
            let idle = io.idle().map_err(Error::Controller)?;
            self.check_time(io)?;
            if idle {
                return Ok(());
            }
        }
    }

    fn stage<C: Controller, T>(
        &mut self,
        io: &mut C,
        operation: impl FnOnce(&mut C) -> Result<T, C::Error>,
    ) -> Result<T, Error<C::Error>> {
        self.check(io)?;
        let result = operation(io).map_err(Error::Controller)?;
        self.wait_idle(io)?;
        Ok(result)
    }

    fn read<C: Controller>(
        &mut self,
        io: &mut C,
        offset: usize,
        len: usize,
    ) -> Result<[u8; WORD], Error<C::Error>> {
        self.stage(io, |io| io.begin_read(offset, len))?;
        let bytes = io.read_result().map_err(Error::Controller)?;
        self.check_time(io)?;
        Ok(bytes)
    }
}

impl<C: Controller> Psram<C> {
    /// Take ownership without accessing powered-down hardware.
    #[must_use]
    pub const fn new(io: C) -> Self {
        Self {
            io,
            state: State::Offline,
        }
    }

    /// Cold initialize an offline controller. Rebuild any previous data after success.
    /// An interrupted initialization can be retried on this same owner.
    ///
    /// # Errors
    /// Returns an error on an incompatible state, timeout, controller fault or failed calibration.
    pub fn cold_start(&mut self, mut limit: Limit) -> Result<(), Error<C::Error>> {
        if self.state != State::Offline {
            return Err(Error::Unavailable);
        }
        self.initialize(true, &mut limit)
    }

    /// Revoke access, drain all users of the bus, then gate the controller clock.
    ///
    /// # Errors
    /// Requires a ready controller. On timeout or bus failure, only cold recovery is allowed.
    pub fn sleep(&mut self, mut limit: Limit) -> Result<(), Error<C::Error>> {
        self.sleep_with_limit(&mut limit)
    }

    /// Gate the controller using the remaining allowance from the caller's current job.
    /// # Errors
    /// Same availability and recovery behavior as [`Self::sleep`].
    pub fn sleep_with_limit(&mut self, limit: &mut Limit) -> Result<(), Error<C::Error>> {
        if self.state != State::Ready {
            return Err(Error::Unavailable);
        }
        self.state = State::Offline;
        limit.wait_idle(&mut self.io)?;
        // No controller status register can be polled after gating its clock.
        self.io
            .issue(Action::GateClock)
            .map_err(Error::Controller)?;
        limit.check_time(&self.io)?;
        self.state = State::Sleeping;
        Ok(())
    }

    /// Resume only a previously sleeping controller. Unknown retention leaves the
    /// mapping offline for an explicit cold start and upper-layer rebuild.
    ///
    /// # Errors
    /// Returns an error on an incompatible state, timeout, controller fault or failed calibration.
    pub fn wake(
        &mut self,
        retention: Retention,
        mut limit: Limit,
    ) -> Result<Wake, Error<C::Error>> {
        self.wake_with_limit(retention, &mut limit)
    }

    /// Resume using the same deadline and poll allowance as the caller's follow-up reads.
    /// # Errors
    /// Same availability and recovery behavior as [`Self::wake`].
    pub fn wake_with_limit(
        &mut self,
        retention: Retention,
        limit: &mut Limit,
    ) -> Result<Wake, Error<C::Error>> {
        if self.state != State::Sleeping {
            return Err(Error::Unavailable);
        }
        self.state = State::Offline;
        if retention == Retention::UnknownOrLost {
            return Ok(Wake::ContentsLost);
        }
        self.initialize(false, limit)?;
        Ok(Wake::Retained)
    }

    /// Revoke access after the caller detects corrupt or untrusted data.
    /// This performs no I/O. Cold-initialize this owner and rebuild its
    /// contents before publishing any buffers again.
    pub const fn invalidate_contents(&mut self) {
        self.state = State::Offline;
    }

    /// Borrow an exclusive byte range relative to the start of usable memory.
    /// Offset zero designates the first byte *after* the reserved calibration word.
    ///
    /// # Errors
    /// Rejects access unless ready, a reversed range, or any endpoint above `USABLE_BYTES`.
    pub fn buffer(&mut self, range: Range<usize>) -> Result<Buffer<'_, C>, Error<C::Error>> {
        if self.state != State::Ready {
            return Err(Error::Unavailable);
        }
        if range.start > range.end || range.end > USABLE_BYTES {
            return Err(Error::OutOfBounds);
        }
        Ok(Buffer {
            ram: self,
            range: range.start + WORD..range.end + WORD,
        })
    }

    /// Destructively check the first and last usable words and the word address
    /// lines for a 2 MiB device. Run only before the caller stores any data.
    /// This writes test words to user memory and leaves their values in place.
    ///
    /// # Errors
    /// Any mismatch, timeout or controller error closes access until a new cold start.
    /// Requires a ready controller.
    pub fn probe_capacity(&mut self, mut limit: Limit) -> Result<(), Error<C::Error>> {
        if self.state != State::Ready {
            return Err(Error::Unavailable);
        }
        self.state = State::Offline;
        limit.wait_idle(&mut self.io)?;
        let offsets = || {
            // Use 12 as the reference word, so changing either lower word address
            // bit tests addresses 4 and 8 without overwriting the calibration word.
            [WORD, CAPACITY - WORD, 2 * WORD, 3 * WORD]
                .into_iter()
                .chain((4..CAPACITY.trailing_zeros()).map(|bit| (3 * WORD) ^ (1 << bit)))
        };
        let marker = |offset: usize| {
            let [a, b, c, ..] = offset.to_le_bytes();
            [a ^ 0xa5, b ^ 0xcb, c ^ 0x63, 0x4e]
        };
        for offset in offsets() {
            limit.stage(&mut self.io, |io| io.write(offset, &marker(offset)))?;
        }
        for offset in offsets() {
            if limit.read(&mut self.io, offset, WORD)? != marker(offset) {
                return Err(Error::ProbeMismatch);
            }
        }
        self.state = State::Ready;
        Ok(())
    }

    fn initialize(&mut self, cold: bool, limit: &mut Limit) -> Result<(), Error<C::Error>> {
        limit.stage(&mut self.io, |io| io.issue(Action::EnableClock))?;
        if cold {
            for action in [
                Action::PrepareCold,
                Action::ResetEnable,
                Action::Reset,
                Action::EnterQuad,
            ] {
                limit.stage(&mut self.io, |io| io.issue(action))?;
            }
        }
        limit.stage(&mut self.io, |io| io.issue(Action::ConfigureAccess))?;

        limit.stage(&mut self.io, |io| io.write(0, &PATTERN))?;
        let mut passing = 0u16;
        for tap in 0..16 {
            if self.probe(tap, limit)? == PATTERN {
                passing |= 1 << tap;
            }
        }
        let tap = capture_delay(passing).ok_or(Error::Calibration)?;
        limit.stage(&mut self.io, |io| io.write(0, &VERIFY_PATTERN))?;
        if self.probe(tap, limit)? != VERIFY_PATTERN {
            return Err(Error::Calibration);
        }
        self.state = State::Ready;
        Ok(())
    }

    fn probe(&mut self, tap: u8, limit: &mut Limit) -> Result<[u8; WORD], Error<C::Error>> {
        limit.stage(&mut self.io, |io| io.issue(Action::SetReadDelay(tap)))?;
        limit.read(&mut self.io, 0, WORD)
    }
}

impl<C: Controller> Buffer<'_, C> {
    /// Read starting at a byte offset relative to this view.
    ///
    /// # Errors
    /// Returns a range or availability error before starting. On timeout or controller
    /// error, the destination may be partially updated and this view becomes unavailable.
    pub fn read(
        &mut self,
        offset: usize,
        output: &mut [u8],
        mut limit: Limit,
    ) -> Result<(), Error<C::Error>> {
        self.read_with_limit(offset, output, &mut limit)
    }

    /// Read while debiting an existing absolute deadline and poll allowance.
    /// Reuse the same limit across all reads of a single bounded foreground job.
    /// # Errors
    /// Same range, timeout and recovery behavior as [`Self::read`].
    pub fn read_with_limit(
        &mut self,
        offset: usize,
        output: &mut [u8],
        limit: &mut Limit,
    ) -> Result<(), Error<C::Error>> {
        self.transfer(offset, output.len(), limit, |limit, io, physical, part| {
            let bytes = limit.read(io, physical, part.len())?;
            output[part.clone()].copy_from_slice(&bytes[..part.len()]);
            Ok(())
        })
    }

    /// Write starting at a byte offset relative to this view.
    ///
    /// # Errors
    /// Returns a range or availability error before starting. On timeout or controller
    /// error, the write may have partially completed and this view becomes unavailable.
    pub fn write(
        &mut self,
        offset: usize,
        input: &[u8],
        mut limit: Limit,
    ) -> Result<(), Error<C::Error>> {
        self.write_with_limit(offset, input, &mut limit)
    }

    /// Write while debiting the shared deadline and poll allowance for a foreground job.
    /// # Errors
    /// Same range, timeout and recovery behavior as [`Self::write`].
    pub fn write_with_limit(
        &mut self,
        offset: usize,
        input: &[u8],
        limit: &mut Limit,
    ) -> Result<(), Error<C::Error>> {
        self.transfer(offset, input.len(), limit, |limit, io, physical, part| {
            limit.stage(io, |io| io.write(physical, &input[part]))
        })
    }

    fn transfer(
        &mut self,
        offset: usize,
        len: usize,
        limit: &mut Limit,
        mut chunk: impl FnMut(&mut Limit, &mut C, usize, Range<usize>) -> Result<(), Error<C::Error>>,
    ) -> Result<(), Error<C::Error>> {
        if self.ram.state != State::Ready {
            return Err(Error::Unavailable);
        }
        if offset > self.range.len() || len > self.range.len() - offset {
            return Err(Error::OutOfBounds);
        }
        if len == 0 {
            return Ok(());
        }

        self.ram.state = State::Offline;
        let io = &mut self.ram.io;
        limit.wait_idle(io)?;
        let start_address = self.range.start + offset;
        let mut start = 0;
        while start < len {
            let address = start_address + start;
            let end = (start + WORD - (address % WORD)).min(len);
            chunk(limit, io, address, start..end)?;
            start = end;
        }
        self.ram.state = State::Ready;
        Ok(())
    }
}

fn capture_delay(passing: u16) -> Option<u8> {
    let mut start = 0;
    let mut best_start = 0;
    let mut best_len = 0;
    for end in 0..=16 {
        if end < 16 && passing & (1 << end) != 0 {
            continue;
        }
        if end - start > best_len {
            best_start = start;
            best_len = end - start;
        }
        start = end + 1;
    }
    (best_len != 0).then(|| best_start + (best_len - 1) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favors_the_widest_passing_window_and_breaks_ties_at_the_earlier_one() {
        assert_eq!(capture_delay(0x0782), Some(8)); // tap 1 or taps 7 through 10
        assert_eq!(capture_delay(0x0330), Some(4)); // 4,5 and 8,9 are equally wide
    }

    #[test]
    fn selects_a_passing_midpoint_including_single_taps_and_the_upper_edge() {
        assert_eq!(capture_delay(0x8000), Some(15));
        assert_eq!(capture_delay(0x003c), Some(3)); // taps 2 through 5
        assert_eq!(capture_delay(0xe000), Some(14));
        assert_eq!(capture_delay(0x1100), Some(8)); // disconnected windows
        assert_eq!(capture_delay(0xffff), Some(7));
        assert_eq!(capture_delay(0), None);
    }
}
