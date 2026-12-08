// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Incremental panel command sequences with caller-supplied time and admission.

use core::fmt;
use moteframe_core::DisplayBus;

use super::{DcsDisplay, InitStep};

/// Progress from a single nonblocking poll of the sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceProgress {
    /// One synchronous command was sent.
    CommandSent,
    /// The command was deferred without bus access.
    Deferred,
    /// Panel settling is in progress.
    Waiting {
        /// Earliest next progress time in the caller's microsecond clock.
        until_us: u64,
    },
    /// Every command and wait finished.
    Complete,
}

/// An incremental panel sequence failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceError<E> {
    /// A bus command failed and may have been partially sent.
    Bus(E),
    /// Time moved backwards or the settling deadline could not be represented.
    Clock,
    /// The sequence stopped on an earlier error.
    RecoveryRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Active,
    Complete,
    Faulted,
}

/// Exclusive, single-use panel command sequence.
///
/// The caller may schedule other work between steps. Dropping an unfinished
/// sequence leaves panel drawing disabled. Recover the bus and reset the panel
/// as required by its profile before starting a new sequence after a failure.
#[must_use]
pub struct CommandSequence<'display, 'steps, B> {
    display: &'display mut DcsDisplay<B>,
    progress: Progress<'steps>,
}

/// Single-use sequence that owns the display and can live in a state machine.
/// Drawing remains disabled until a wake sequence succeeds.
#[must_use]
pub struct OwnedCommandSequence<'steps, B> {
    display: DcsDisplay<B>,
    progress: Progress<'steps>,
}

#[derive(Debug)]
struct Progress<'steps> {
    steps: &'steps [InitStep<'steps>],
    last_us: u64,
    wait_until: Option<u64>,
    enable_drawing: bool,
    state: State,
}

impl<B> fmt::Debug for CommandSequence<'_, '_, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandSequence")
            .field("remaining_steps", &self.progress.steps.len())
            .field("wait_until", &self.progress.wait_until)
            .field("state", &self.progress.state)
            .finish_non_exhaustive()
    }
}

impl<'display, 'steps, B: DisplayBus> CommandSequence<'display, 'steps, B> {
    pub(super) fn new(
        display: &'display mut DcsDisplay<B>,
        steps: &'steps [InitStep<'steps>],
        enable_drawing: bool,
    ) -> Self {
        display.invalidate();
        Self {
            display,
            progress: Progress::new(steps, enable_drawing),
        }
    }

    /// Advance using a fresh, monotonic microsecond reading.
    ///
    /// At most one synchronous bus command may run. The admission callback
    /// runs only immediately before a command. Return true only when its full
    /// time budget fits. Settling waits return a deadline without blocking.
    /// Supply a clock that advances while the panel is settling.
    ///
    /// # Errors
    /// A clock or bus error stops the sequence and prevents any further writes
    /// through it. The first error is returned before the recovery marker.
    pub fn step(
        &mut self,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        self.progress.step(self.display, now_us, allow_command)
    }
}

impl<B> fmt::Debug for OwnedCommandSequence<'_, B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OwnedCommandSequence")
            .field("remaining_steps", &self.progress.steps.len())
            .field("wait_until", &self.progress.wait_until)
            .field("state", &self.progress.state)
            .finish_non_exhaustive()
    }
}

impl<'steps, B: DisplayBus> OwnedCommandSequence<'steps, B> {
    pub(super) fn new(
        mut display: DcsDisplay<B>,
        steps: &'steps [InitStep<'steps>],
        enable_drawing: bool,
    ) -> Self {
        display.invalidate();
        Self {
            display,
            progress: Progress::new(steps, enable_drawing),
        }
    }

    /// Advance at most one command using the same rules as [`CommandSequence::step`].
    /// # Errors
    /// Returns the first clock or bus error, then requires recovery.
    pub fn step(
        &mut self,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        self.progress.step(&mut self.display, now_us, allow_command)
    }

    /// Whether all commands and waits completed successfully.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.progress.state == State::Complete
    }

    /// Reclaim the display. An incomplete sequence leaves drawing disabled.
    #[must_use]
    pub fn into_display(self) -> DcsDisplay<B> {
        self.display
    }
}

impl<'steps> Progress<'steps> {
    const fn new(steps: &'steps [InitStep<'steps>], enable_drawing: bool) -> Self {
        Self {
            steps,
            last_us: 0,
            wait_until: None,
            enable_drawing,
            state: State::Active,
        }
    }

    fn step<B: DisplayBus>(
        &mut self,
        display: &mut DcsDisplay<B>,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        match self.state {
            State::Complete => return Ok(SequenceProgress::Complete),
            State::Faulted => return Err(SequenceError::RecoveryRequired),
            State::Active => {}
        }
        let result = self.advance(display, now_us, allow_command);
        if result.is_err() {
            self.state = State::Faulted;
        }
        result
    }

    fn advance<B: DisplayBus>(
        &mut self,
        display: &mut DcsDisplay<B>,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        if now_us < self.last_us {
            return Err(SequenceError::Clock);
        }
        self.last_us = now_us;
        if let Some(until_us) = self.wait_until {
            if now_us < until_us {
                return Ok(SequenceProgress::Waiting { until_us });
            }
            self.wait_until = None;
        }
        let Some((step, following)) = self.steps.split_first() else {
            display.initialized = self.enable_drawing;
            self.state = State::Complete;
            return Ok(SequenceProgress::Complete);
        };
        let progress = match *step {
            InitStep::Command(command, data) => {
                if !allow_command() {
                    return Ok(SequenceProgress::Deferred);
                }
                display
                    .bus
                    .command(command, data)
                    .map_err(SequenceError::Bus)?;
                SequenceProgress::CommandSent
            }
            InitStep::DelayMs(delay) => {
                // Start timing on a fresh poll after the previous command.
                let until_us = now_us
                    .checked_add(u64::from(delay) * 1_000)
                    .ok_or(SequenceError::Clock)?;
                self.wait_until = Some(until_us);
                SequenceProgress::Waiting { until_us }
            }
        };
        self.steps = following;
        Ok(progress)
    }
}
