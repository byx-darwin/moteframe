//! Timing of consecutive service attempts, including both window edges.

/// Debugger-visible state of a measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Status {
    /// No GATT service window has started for the current request.
    Idle = 0,
    /// GATT service is running. Published counters are provisional.
    Running = 1,
    /// No measurable poll interval, or the clock became invalid.
    Unavailable = 2,
    /// A valid measurement without a configured limit.
    Measured = 3,
    /// A valid measurement within the configured limit.
    WithinBudget = 4,
    /// A valid measurement exceeded the configured limit.
    Exceeded = 5,
}

/// Completed service window with saturated debugger counters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    /// Number of attempted HCI service calls.
    pub polls: u32,
    /// Largest observed gap, saturated at `u32::MAX` microseconds.
    pub max_gap_us: u32,
    /// Timing outcome for this window.
    pub status: Status,
}

/// Allocation-free state for one active BLE service window.
#[derive(Debug)]
pub struct ServiceTiming {
    last_us: u64,
    max_gap_us: u64,
    polls: u32,
    valid: bool,
}

impl ServiceTiming {
    /// Start a window immediately before entering the service loop.
    #[must_use]
    pub const fn new(now_us: u64) -> Self {
        Self {
            last_us: now_us,
            max_gap_us: 0,
            polls: 0,
            valid: true,
        }
    }

    /// Mark the clock invalid without changing the measured data.
    pub const fn invalidate(&mut self) {
        self.valid = false;
    }

    /// Record an attempt just before calling the controller.
    pub fn poll(&mut self, now_us: u64) {
        if let Some(gap) = now_us.checked_sub(self.last_us) {
            self.max_gap_us = self.max_gap_us.max(gap);
        } else {
            self.invalidate();
        }
        self.last_us = now_us;
        self.polls = self.polls.saturating_add(1);
    }

    /// Counter sample through the last poll, suitable for live diagnostics.
    #[must_use]
    pub fn progress(&self) -> (u32, u32) {
        (self.polls, saturate_gap(self.max_gap_us))
    }

    /// Compare the maximum, including time since the last call, to the limit.
    /// A limit of zero requests a measurement without a budget verdict.
    #[must_use]
    pub fn report(&self, now_us: u64, limit_us: u32) -> Report {
        let tail = now_us.checked_sub(self.last_us);
        let max_gap_us = self.max_gap_us.max(tail.unwrap_or(0));
        let status = if !self.valid || tail.is_none() || self.polls == 0 || max_gap_us == 0 {
            Status::Unavailable
        } else if limit_us == 0 {
            Status::Measured
        } else if max_gap_us > u64::from(limit_us) {
            Status::Exceeded
        } else {
            Status::WithinBudget
        };
        Report {
            polls: self.polls,
            max_gap_us: saturate_gap(max_gap_us),
            status,
        }
    }
}

fn saturate_gap(gap_us: u64) -> u32 {
    u32::try_from(gap_us).unwrap_or(u32::MAX)
}
