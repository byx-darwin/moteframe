// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

use core::fmt;
use core::num::NonZeroU32;

use super::{Point, Touch, TouchConfig, TouchEvent, TouchSample};
use crate::{EventQueue, InputError, check_time};

/// A decoded single-contact snapshot supplied by the board's touch adapter.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchReading {
    /// The controller explicitly reports that no contact is present.
    Released,
    /// One trusted contact in logical display coordinates.
    Contact(Point),
    /// The current contact cannot be trusted after a reset, timeout, or fault.
    Unreliable,
}

#[derive(Clone, Copy)]
enum Sync {
    AwaitRelease,
    Tracking,
    CancelPending(u64),
}

/// Adapts touch status snapshots to the normal single-contact recognizer.
///
/// Starts by waiting for a trusted release. If readings become unreliable,
/// any active gesture is cancelled and sampling again waits for a release.
/// The caller reports failed or interrupted reads. A configured report
/// timeout is checked before accepting another reading and on explicit polls.
pub struct TouchTracker {
    touch: Touch,
    sync: Sync,
    report_timeout_us: Option<NonZeroU32>,
    last_poll_us: u64,
}

impl fmt::Debug for TouchTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TouchTracker")
            .field("tracking", &matches!(self.sync, Sync::Tracking))
            .finish_non_exhaustive()
    }
}

impl TouchTracker {
    /// Create an adapter for a new boot epoch.
    #[must_use]
    pub const fn new(config: TouchConfig) -> Self {
        Self {
            touch: Touch::new(config),
            sync: Sync::AwaitRelease,
            report_timeout_us: None,
            last_poll_us: 0,
        }
    }

    /// Create a tracker that cancels an active touch after a gap in fresh reports.
    ///
    /// Set the microsecond limit from the controller's report cadence and the
    /// board's scheduling allowance. A report at or after the limit cannot
    /// finish the expired gesture. A trusted release re-arms the tracker.
    #[must_use]
    pub const fn with_report_timeout(config: TouchConfig, timeout_us: NonZeroU32) -> Self {
        Self {
            report_timeout_us: Some(timeout_us),
            ..Self::new(config)
        }
    }

    /// Check for a missing report without reading the controller.
    ///
    /// Uses the last accepted contact timestamp and only publishes cancellation.
    ///
    /// # Errors
    /// Rejects a regressed timestamp. A full queue retains a pending
    /// cancellation, which must be delivered before later input is accepted.
    pub fn poll_report_timeout<const N: usize>(
        &mut self,
        now_us: u64,
        events: &mut EventQueue<TouchEvent, N>,
    ) -> Result<(), InputError> {
        self.check_reports(now_us, events)?;
        self.last_poll_us = now_us;
        Ok(())
    }

    /// Apply one complete reading at a monotonic microsecond timestamp.
    ///
    /// During recovery, contact readings are ignored until explicitly released.
    /// Release ends the gesture at the last reported contact position. Active
    /// readings can produce a hold after the configured interval even with
    /// small coordinate changes.
    ///
    /// # Errors
    /// A regressed clock is rejected. An out-of-bounds point while tracking
    /// cancels any active contact, returns `OutOfBounds`, and requires a
    /// trusted release. Retry a reading rejected by a full queue before
    /// advancing the input stream. If cancellation is blocked by the queue,
    /// the adapter returns `Full`, latches the fault timestamp, and delivers
    /// cancellation before accepting later input.
    /// The queue retains all previously accepted events.
    pub fn observe<const N: usize>(
        &mut self,
        reading: TouchReading,
        now_us: u64,
        events: &mut EventQueue<TouchEvent, N>,
    ) -> Result<(), InputError> {
        self.check_reports(now_us, events)?;
        if !matches!(self.sync, Sync::Tracking) {
            if reading == TouchReading::Released {
                self.sync = Sync::Tracking;
            }
            self.touch.last = Some(now_us);
            return Ok(());
        }

        if let TouchReading::Contact(point) = reading
            && let Err(error) = self.touch.config.validate(point)
        {
            self.request_cancel(now_us, events)?;
            return Err(error);
        }
        match (reading, self.touch.contact) {
            (TouchReading::Unreliable, _) => self.request_cancel(now_us, events),
            (TouchReading::Released, Some(contact)) => {
                self.touch
                    .update(TouchSample::Up(contact.position), now_us, events)
            }
            (TouchReading::Released, None) => self.touch.tick(now_us, events),
            (TouchReading::Contact(point), None) => {
                self.touch.update(TouchSample::Down(point), now_us, events)
            }
            (TouchReading::Contact(point), Some(mut contact)) => {
                contact.moved(point);
                if let Some(event) = contact.hold(now_us, self.touch.config) {
                    events.push(event)?;
                }
                self.touch.contact = Some(contact);
                self.touch.last = Some(now_us);
                Ok(())
            }
        }
    }

    fn check_reports<const N: usize>(
        &mut self,
        now_us: u64,
        events: &mut EventQueue<TouchEvent, N>,
    ) -> Result<(), InputError> {
        check_time(Some(self.last_poll_us), now_us)?;
        check_time(self.touch.last, now_us)?;
        if let Sync::CancelPending(at_us) = self.sync {
            check_time(Some(at_us), now_us)?;
            return self.cancel(at_us, events);
        }
        if let Some(timeout) = self.report_timeout_us
            && self.touch.contact.is_some()
            && self
                .touch
                .last
                .is_some_and(|last| now_us - last >= u64::from(timeout.get()))
        {
            self.request_cancel(now_us, events)?;
        }
        Ok(())
    }

    fn request_cancel<const N: usize>(
        &mut self,
        at_us: u64,
        events: &mut EventQueue<TouchEvent, N>,
    ) -> Result<(), InputError> {
        self.sync = Sync::CancelPending(at_us);
        self.cancel(at_us, events)
    }

    fn cancel<const N: usize>(
        &mut self,
        at_us: u64,
        events: &mut EventQueue<TouchEvent, N>,
    ) -> Result<(), InputError> {
        self.touch.update(TouchSample::Cancel, at_us, events)?;
        self.sync = Sync::AwaitRelease;
        Ok(())
    }
}
