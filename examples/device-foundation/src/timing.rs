// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Optional measurement of the time between BLE service attempts.

use crate::{Link, VALUE_BYTES, services::ReceiveError};
use core::{fmt, num::NonZeroU32};
use moteframe_ble::{NotificationBackend, WriteSlot};

/// Service timing observed from the start of one measurement window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimingReport {
    /// Number of poll attempts, including failures.
    pub polls: u32,
    /// Longest gap in microseconds, including the initial and current gaps.
    pub max_gap_us: u64,
    /// Caller-supplied maximum permitted gap in microseconds.
    pub limit_us: NonZeroU32,
    /// The clock stepped backwards at least once during this window.
    pub clock_regressed: bool,
}

impl TimingReport {
    /// A window needs at least one poll and measurable elapsed time.
    /// Any clock regression or excessive gap prevents a passing report.
    #[must_use]
    pub const fn within_budget(self) -> bool {
        self.polls != 0
            && self.max_gap_us != 0
            && !self.clock_regressed
            && self.max_gap_us <= self.limit_us.get() as u64
    }
}

/// Measure actual calls to a [Link] using a caller-supplied monotonic clock.
///
/// The clock supplies microseconds in one epoch and must already extend any
/// hardware counter wrap. The wrapper delegates all link operations unmodified.
pub struct TimedLink<B, C> {
    inner: B,
    clock: C,
    last_poll_us: u64,
    last_sample_us: u64,
    report: TimingReport,
}

impl<B, C> fmt::Debug for TimedLink<B, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimedLink")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl<B, C: FnMut() -> u64> TimedLink<B, C> {
    /// Start measuring at the current clock reading, without polling the link.
    #[must_use]
    pub fn new(inner: B, mut clock: C, limit_us: NonZeroU32) -> Self {
        let now = clock();
        Self {
            inner,
            clock,
            last_poll_us: now,
            last_sample_us: now,
            report: TimingReport {
                polls: 0,
                max_gap_us: 0,
                limit_us,
                clock_regressed: false,
            },
        }
    }

    /// Inspect the link adapter.
    pub const fn inner(&self) -> &B {
        &self.inner
    }

    /// Configure or inject work into the adapter. Call [`Link::poll`] on the
    /// wrapper to have the attempt included in the measurements.
    pub const fn inner_mut(&mut self) -> &mut B {
        &mut self.inner
    }

    /// Sample the end of the window so far, including time since the last poll.
    /// Reading timing does not increment the poll count or move the last poll.
    #[must_use]
    pub fn timing(&mut self) -> TimingReport {
        self.sample();
        self.report
    }

    fn sample(&mut self) -> u64 {
        let now = (self.clock)();
        if now < self.last_sample_us {
            self.report.clock_regressed = true;
            self.last_poll_us = now;
        }
        self.last_sample_us = now;
        self.report.max_gap_us = self.report.max_gap_us.max(now - self.last_poll_us);
        now
    }
}

impl<B: NotificationBackend, C> NotificationBackend for TimedLink<B, C> {
    type Target = B::Target;
    type Error = B::Error;

    fn notification_capacity(&self, target: Self::Target) -> Result<usize, Self::Error> {
        self.inner.notification_capacity(target)
    }

    fn try_queue_notification(
        &mut self,
        target: Self::Target,
        value: &[u8],
    ) -> Result<(), Self::Error> {
        self.inner.try_queue_notification(target, value)
    }
}

impl<B: Link, C: FnMut() -> u64> Link for TimedLink<B, C> {
    fn poll(&mut self) -> Result<Option<Self::Target>, Self::Error> {
        self.last_poll_us = self.sample();
        self.report.polls = self.report.polls.saturating_add(1);
        self.inner.poll()
    }

    fn receive(
        &mut self,
        slot: &mut WriteSlot<Self::Target, VALUE_BYTES>,
    ) -> Result<(), ReceiveError<Self::Error>> {
        self.inner.receive(slot)
    }

    fn definitely_not_queued(&self, error: &Self::Error) -> bool {
        self.inner.definitely_not_queued(error)
    }
}
