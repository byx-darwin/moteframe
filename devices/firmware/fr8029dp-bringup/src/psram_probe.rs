//! PSRAM retention checks for board-owned memory and the SRAM probe.
use core::ops::Range;

use fr8029dp_chip::psram::{Controller, Error, Limit, Psram, Retention, USABLE_BYTES, Wake};

const WORD_BYTES: usize = 4;
const SENTINELS: [[u8; WORD_BYTES]; 2] = [[0x25, 0x4a, 0x83, 0xd6], [0xe7, 0x91, 0x6c, 0x38]];
const DIAGNOSTIC: RetentionProbe = RetentionProbe {
    offsets: [0, USABLE_BYTES - WORD_BYTES],
};

/// The board's proposed retention check locations are invalid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetentionLayoutError {
    /// A word is not aligned or does not fit wholly in usable memory.
    Address,
    /// Both words use the same address.
    Duplicate,
    /// A protected range is reversed or extends outside usable memory.
    ProtectedRange,
    /// A word intersects a protected range.
    Overlap,
}

/// Retention check using two words reserved by the board.
///
/// Use this layout and the same PSRAM owner across sleep and wake. The board
/// must keep both words reserved and supply every live allocation to `new`.
/// Passing the check verifies the two words. Power retention for the rest of
/// the memory still depends on the board.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetentionProbe {
    offsets: [usize; 2],
}

impl RetentionProbe {
    /// Validate two reserved word offsets against the board's live allocations.
    ///
    /// Offsets and ranges are relative to the first usable byte, after the
    /// calibration word. This can run at compile time and performs no I/O.
    ///
    /// # Errors
    /// Returns the first invalid address, duplicate word, invalid protected
    /// range, or overlap.
    pub const fn new(
        offsets: [usize; 2],
        protected: &[Range<usize>],
    ) -> Result<Self, RetentionLayoutError> {
        let [first, second] = offsets;
        let last = USABLE_BYTES - WORD_BYTES;
        if first > last
            || second > last
            || !first.is_multiple_of(WORD_BYTES)
            || !second.is_multiple_of(WORD_BYTES)
        {
            return Err(RetentionLayoutError::Address);
        }
        if first == second {
            return Err(RetentionLayoutError::Duplicate);
        }
        let mut ranges = protected;
        while let Some((range, rest)) = ranges.split_first() {
            if range.start > range.end || range.end > USABLE_BYTES {
                return Err(RetentionLayoutError::ProtectedRange);
            }
            if range.start < range.end && (overlaps(first, range) || overlaps(second, range)) {
                return Err(RetentionLayoutError::Overlap);
            }
            ranges = rest;
        }
        Ok(Self { offsets })
    }

    /// Write and check only the reserved words, then gate QSPI.
    ///
    /// # Errors
    /// Returns the first buffer, readback, deadline or controller error. A
    /// failed readback prevents clock gating. The full sequence shares `limit`.
    pub fn prepare<C: Controller>(
        &self,
        ram: &mut Psram<C>,
        mut limit: Limit,
    ) -> Result<(), Error<C::Error>> {
        for (offset, expected) in self.offsets.into_iter().zip(SENTINELS) {
            ram.buffer(offset..offset + WORD_BYTES)?
                .write_with_limit(0, &expected, &mut limit)?;
        }
        self.check(ram, &mut limit)?;
        ram.sleep_with_limit(&mut limit)
    }

    /// With confirmed power retention, recalibrate and check both reserved words.
    /// With unknown or lost power, return `ContentsLost` for a cold reload.
    ///
    /// # Errors
    /// Returns an error if PSRAM is not sleeping. If calibration or readback
    /// fails after sleep, cold-start the same owner before rebuilding buffers.
    pub fn wake<C: Controller>(
        &self,
        ram: &mut Psram<C>,
        retention: Retention,
        mut limit: Limit,
    ) -> Result<Wake, Error<C::Error>> {
        let wake = ram.wake_with_limit(retention, &mut limit)?;
        if wake == Wake::Retained {
            self.check(ram, &mut limit)
                .inspect_err(|_| ram.invalidate_contents())?;
        }
        Ok(wake)
    }

    fn check<C: Controller>(
        &self,
        ram: &mut Psram<C>,
        limit: &mut Limit,
    ) -> Result<(), Error<C::Error>> {
        for (offset, expected) in self.offsets.into_iter().zip(SENTINELS) {
            let mut observed = [0; WORD_BYTES];
            ram.buffer(offset..offset + WORD_BYTES)?
                .read_with_limit(0, &mut observed, limit)?;
            if observed != expected {
                return Err(Error::ProbeMismatch);
            }
        }
        Ok(())
    }
}

const fn overlaps(offset: usize, range: &Range<usize>) -> bool {
    offset < range.end && range.start < offset + WORD_BYTES
}

/// Write and verify distinct probe words at both usable ends, then gate QSPI.
///
/// # Errors
/// Returns the first buffer, deadline or controller failure. This diagnostic
/// overwrites those user words and requires exclusively owned, idle PSRAM.
pub fn prepare_retention<C: Controller>(
    ram: &mut Psram<C>,
    limit: Limit,
) -> Result<(), Error<C::Error>> {
    DIAGNOSTIC.prepare(ram, limit)
}

/// Recalibrate and compare both probe words after QSPI clock gating.
///
/// Use this path on a powered device when the diagnostic has only gated the
/// QSPI controller. The caller must keep using the same PSRAM owner.
///
/// # Errors
/// Returns any wake or buffer failure, or `ProbeMismatch` on data loss.
pub fn verify_retention<C: Controller>(
    ram: &mut Psram<C>,
    limit: Limit,
) -> Result<(), Error<C::Error>> {
    if DIAGNOSTIC.wake(ram, Retention::Confirmed, limit)? != Wake::Retained {
        return Err(Error::ProbeMismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
