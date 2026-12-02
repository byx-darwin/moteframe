//! Product-side helpers for exercise state management, compact summaries and sleep windows.
use super::Status;

/// One retained exercise state. Calculate the transition before operating the
/// product hardware and adopt the new state only after its successful action.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SportState {
    status: u8,
    mode: u8,
}
impl SportState {
    /// Propose the state following the requested action and mode. Extended
    /// modes are accepted here and must be registered by the product.
    ///
    /// # Errors
    /// Invalid actions return `Format`; a state or mode mismatch returns `Conflict`.
    pub fn transition(self, action: u8, mode: u8) -> Result<Self, Status> {
        if action > 3 {
            return Err(Status::Format);
        }
        let status = match (self.status, action) {
            (0, 1) => 1,
            (1 | 2, 0) if self.mode == mode => 0,
            (1, 2) if self.mode == mode => 2,
            (2, 3) if self.mode == mode => 1,
            _ => return Err(Status::Conflict),
        };
        Ok(Self { status, mode })
    }
    /// The two-byte reply to exercise control/status.
    #[must_use]
    pub const fn wire(self) -> [u8; 2] {
        [self.status, self.mode]
    }
}

/// Full-width source fields for the current exercise summary or end event.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ExerciseSummary {
    /// Registered exercise mode.
    pub mode: u8,
    /// Start time in Unix seconds.
    pub start_utc: u32,
    /// Full elapsed time, retained in long history.
    pub duration_seconds: u32,
    /// Accumulated steps.
    pub steps: u32,
    /// Accumulated metres, encoded in three bytes in the compact summary.
    pub metres: u32,
    /// Accumulated energy in kilocalories.
    pub kilocalories: u16,
}
impl core::fmt::Debug for ExerciseSummary {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ExerciseSummary").finish_non_exhaustive()
    }
}
impl ExerciseSummary {
    /// Encode the 16-byte control reply/event. Durations saturate at 65,535 s.
    ///
    /// # Errors
    /// Returns `Unavailable` when distance cannot be represented in 24 bits.
    pub fn compact(self) -> Result<[u8; 16], Status> {
        if self.metres > 0x00ff_ffff {
            return Err(Status::Unavailable);
        }
        let mut result = [0; 16];
        result[0] = self.mode;
        result[1..5].copy_from_slice(&self.start_utc.to_le_bytes());
        result[5..7].copy_from_slice(
            &u16::try_from(self.duration_seconds)
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        result[7..11].copy_from_slice(&self.steps.to_le_bytes());
        result[11..14].copy_from_slice(&self.metres.to_le_bytes()[..3]);
        result[14..16].copy_from_slice(&self.kilocalories.to_le_bytes());
        Ok(result)
    }
}

/// Accumulator for disjoint, observed sleep stages in a half-open UTC window.
pub struct SleepWindow {
    start: u32,
    end: u32,
    seconds: [u64; 4],
}
impl core::fmt::Debug for SleepWindow {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SleepWindow").finish_non_exhaustive()
    }
}
impl SleepWindow {
    /// Create an empty accumulator over the requested window.
    ///
    /// # Errors
    /// Returns `Format` if the end does not follow the start.
    pub fn new(start: u32, end: u32) -> Result<Self, Status> {
        if start >= end {
            return Err(Status::Format);
        }
        Ok(Self {
            start,
            end,
            seconds: [0; 4],
        })
    }
    /// Add a disjoint segment with an observed end, clipping at both window
    /// boundaries. Stage 5 (interrupted) adds neither awake nor sleep time.
    ///
    /// # Errors
    /// Returns `Format` for a reversed interval or invalid stage, and
    /// `Unavailable` on accumulation overflow.
    pub fn add(&mut self, start: u32, end: u32, stage: u8) -> Result<(), Status> {
        if start > end || !(1..=5).contains(&stage) {
            return Err(Status::Format);
        }
        if stage != 5 {
            let overlap = end.min(self.end).saturating_sub(start.max(self.start));
            let value = &mut self.seconds[usize::from(stage - 1)];
            *value = value
                .checked_add(u64::from(overlap))
                .ok_or(Status::Unavailable)?;
        }
        Ok(())
    }
    /// Total sleep, deep, light, awake and REM, floored to minutes after summing.
    ///
    /// # Errors
    /// Returns `Unavailable` when a duration exceeds the protocol field width.
    pub fn minutes(&self) -> Result<[u16; 5], Status> {
        let [deep, light, awake, rem] = self.seconds;
        let total = deep
            .checked_add(light)
            .and_then(|s| s.checked_add(rem))
            .ok_or(Status::Unavailable)?;
        let mut minutes = [0; 5];
        for (value, seconds) in minutes.iter_mut().zip([total, deep, light, awake, rem]) {
            *value = u16::try_from(seconds / 60).map_err(|_| Status::Unavailable)?;
        }
        Ok(minutes)
    }
}
