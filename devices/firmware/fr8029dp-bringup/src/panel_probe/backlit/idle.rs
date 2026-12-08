//! Idle backlight timing and touch wake, using the existing panel transitions.

use core::{
    fmt,
    num::{NonZeroU32, NonZeroU64},
};
use moteframe_core::{Dimensions, DisplayBus, Rect};
use moteframe_display::{InitStep, Rgb565, SequenceError, SequenceProgress};

use super::{BacklitPanel, OwnedPanelTransition, PanelError, Phase, SetupError, Step};

/// Bounded work the board must admit against the current radio window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelWork {
    /// Turn the light off for a transition or enable it after a configured first-frame wait.
    Backlight,
    /// One panel initialization or sleep command.
    Command,
    /// One rendered segment, or frame completion with possible backlight enable.
    Draw,
}

/// Progress from one poll of the idle-controlled panel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleStep {
    /// Awake and idle, with no wake or sleep work to do.
    Visible,
    /// Fully asleep without a pending wake.
    Asleep,
    /// Backlight or drawing work could not start in this window.
    Deferred,
    /// Backlight turned off and the command sequence is queued.
    TransitionStarted,
    /// Command sequence progress or settling after the first frame.
    Transition(SequenceProgress),
    /// One draw step or frame completion.
    Draw(Step),
}

/// Panel state for correlating a board current capture with the display workload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelPowerState {
    /// Backlight enabled with an update pending or in progress.
    LitRefresh,
    /// Backlight enabled with the full update complete.
    LitIdle,
    /// Sleep commands and settling completed without a pending wake.
    Asleep,
    /// Cold start, first frame, wake, sleep or failure outside a steady window.
    Unsettled,
}

/// An idle-controlled panel operation failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdleError<E, L, S> {
    /// The clock went backwards or cannot represent the settling deadline. No hardware was accessed.
    Clock,
    /// Starting a wake, sleep or queued patch failed.
    Control(PanelError<E, L>),
    /// The command sequence failed.
    Sequence(SequenceError<E>),
    /// Drawing or presenting a frame failed.
    Draw(PanelError<E, L, S>),
}

enum State<'steps, B, L> {
    Panel(BacklitPanel<B, L>),
    Transition(OwnedPanelTransition<'steps, B, L>),
}

/// Runs first display, idle sleep and touch wake across foreground service calls.
///
/// The owner supplies board-specific commands, an idle timeout and a monotonic
/// microsecond clock. Poll in the same loop or task as the display and radio.
/// Pending touch wake survives admission delays and a sleep already in progress.
pub struct IdlePanel<'steps, B, L> {
    state: Option<State<'steps, B, L>>,
    dimensions: Dimensions,
    pending_patch: Option<Rect>,
    wake: &'steps [InitStep<'steps>],
    sleep: &'steps [InitStep<'steps>],
    idle_us: NonZeroU64,
    first_frame_settle_us: Option<NonZeroU32>,
    show_after_us: Option<NonZeroU64>,
    last_poll_us: u64,
    activity_us: u64,
    wake_requested: bool,
}

impl<B, L> fmt::Debug for IdlePanel<'_, B, L> {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("IdlePanel")
            .field("idle_us", &self.idle_us)
            .field("first_frame_settle_us", &self.first_frame_settle_us)
            .field("wake_requested", &self.wake_requested)
            .finish_non_exhaustive()
    }
}

impl<'steps, B: DisplayBus, L: FnMut(u8) -> Result<(), F>, F> IdlePanel<'steps, B, L> {
    /// Own an initially off panel and request the first frame.
    #[must_use]
    pub const fn new(
        panel: BacklitPanel<B, L>,
        wake: &'steps [InitStep<'steps>],
        sleep: &'steps [InitStep<'steps>],
        idle_us: NonZeroU64,
    ) -> Self {
        Self {
            dimensions: panel.display.logical_dimensions(),
            state: Some(State::Panel(panel)),
            pending_patch: None,
            wake,
            sleep,
            idle_us,
            first_frame_settle_us: None,
            show_after_us: None,
            last_poll_us: 0,
            activity_us: 0,
            wake_requested: true,
        }
    }

    /// Wait before enabling the backlight after each complete first frame.
    ///
    /// The wait starts when the next poll observes the completed transfer.
    /// The light is enabled only in a later admitted [PanelWork::Backlight]
    /// window. Pick the bound from the board's panel specification. A frame
    /// already settling retains its deadline.
    #[must_use]
    pub const fn with_first_frame_settle(mut self, duration_us: NonZeroU32) -> Self {
        self.first_frame_settle_us = Some(duration_us);
        self
    }

    /// Schedule an area of updated caller-owned scene data without panel I/O.
    ///
    /// Merge requests waiting to draw into one bounding rectangle. Render the
    /// entire requested segment, including pixels between disjoint changes.
    /// Changes submitted during a draw are eligible for the next patch. A
    /// product first frame redraws changes queued before its first segment.
    /// This does not wake the panel or renew idle time. Signal fresh input
    /// separately through [Self::step].
    ///
    /// # Errors
    /// Rejects empty or out-of-bounds areas, leaving pending updates intact.
    pub fn invalidate(&mut self, area: Rect) -> Result<(), SetupError> {
        if !area.fits(self.dimensions) {
            return Err(SetupError::Region);
        }
        self.pending_patch = Some(match self.pending_patch {
            Some(pending) => {
                let x = pending.x.min(area.x);
                let y = pending.y.min(area.y);
                let right = (pending.x + pending.width).max(area.x + area.width);
                let bottom = (pending.y + pending.height).max(area.y + area.height);
                Rect::new(x, y, right - x, bottom - y)
            }
            None => area,
        });
        Ok(())
    }

    /// Read the current panel state for a board marker without any I/O.
    #[must_use]
    pub fn power_state(&self) -> PanelPowerState {
        let Some(State::Panel(panel)) = &self.state else {
            return PanelPowerState::Unsettled;
        };
        match panel.phase {
            Phase::Drawing { first: false, .. } => PanelPowerState::LitRefresh,
            Phase::Visible if self.pending_patch.is_some() => PanelPowerState::LitRefresh,
            Phase::Visible => PanelPowerState::LitIdle,
            Phase::Off if !self.wake_requested => PanelPowerState::Asleep,
            _ => PanelPowerState::Unsettled,
        }
    }

    /// Borrow a lit panel to queue updates. Schedule any direct I/O separately.
    ///
    /// For coalesced caller-rendered updates, use [Self::invalidate].
    /// The idle controller owns first-frame drawing and power transitions.
    pub fn visible_panel_mut(&mut self) -> Option<&mut BacklitPanel<B, L>> {
        match self.state.as_mut()? {
            State::Panel(panel)
                if matches!(
                    panel.phase,
                    Phase::Visible | Phase::Drawing { first: false, .. }
                ) =>
            {
                Some(panel)
            }
            _ => None,
        }
    }

    /// Run at most one admitted operation. Settling checks perform no I/O.
    ///
    /// Pass `touched` once for a fresh trusted input event. Repeated readings of
    /// a held or invalid touch should not renew the idle period. A touch at the
    /// deadline renews it before sleep starts. After starting sleep, finish its
    /// commands and waits before acting on a touch to wake. The idle period
    /// starts anew when the first frame becomes visible.
    ///
    /// # Errors
    /// Forwards clock, control, sequence and drawing errors. Use
    /// [Self::into_panel] to reclaim failed hardware for explicit recovery.
    pub fn step<S>(
        &mut self,
        now_us: u64,
        touched: bool,
        scratch: &mut [Rgb565],
        render: impl FnOnce(Rect, &mut [Rgb565]) -> Result<(), S>,
        admit: impl FnOnce(PanelWork) -> bool,
    ) -> Result<IdleStep, IdleError<B::Error, F, S>> {
        if now_us < self.last_poll_us {
            return Err(IdleError::Clock);
        }
        self.last_poll_us = now_us;
        if touched {
            self.activity_us = now_us;
            self.wake_requested = true;
        }

        match self.state.as_mut() {
            Some(State::Transition(transition)) => {
                let progress = transition
                    .step(now_us, || admit(PanelWork::Command))
                    .map_err(IdleError::Sequence)?;
                if progress == SequenceProgress::Complete
                    && let Some(State::Transition(transition)) = self.state.take()
                {
                    self.state = Some(State::Panel(transition.into_panel()));
                }
                Ok(IdleStep::Transition(progress))
            }
            Some(State::Panel(panel)) => match panel.phase {
                Phase::Off if self.wake_requested => self.start(true, admit),
                Phase::Off => Ok(IdleStep::Asleep),
                Phase::Faulted => Err(IdleError::Draw(PanelError::RecoveryRequired)),
                Phase::Visible | Phase::Drawing { first: false, .. }
                    if now_us - self.activity_us >= self.idle_us.get() =>
                {
                    self.wake_requested = false;
                    self.start(false, admit)
                }
                Phase::Visible => {
                    self.wake_requested = false;
                    let Some(area) = self.pending_patch else {
                        return Ok(IdleStep::Visible);
                    };
                    if !admit(PanelWork::Draw) {
                        return Ok(IdleStep::Deferred);
                    }
                    if scratch.is_empty() {
                        return Err(IdleError::Draw(PanelError::EmptyScratch));
                    }
                    panel
                        .queue_product_patch(area)
                        .map_err(IdleError::Control)?;
                    let step = panel
                        .step_with_frame(scratch, render)
                        .map_err(IdleError::Draw)?;
                    self.pending_patch = None;
                    Ok(IdleStep::Draw(step))
                }
                Phase::Drawing { first, ref frame } => {
                    let work = if first
                        && frame.is_complete()
                        && let Some(settle) = self.first_frame_settle_us
                    {
                        let show_after = self
                            .show_after_us
                            .or_else(|| NonZeroU64::from(settle).checked_add(now_us))
                            .ok_or(IdleError::Clock)?;
                        self.show_after_us = Some(show_after);
                        if now_us < show_after.get() {
                            return Ok(IdleStep::Transition(SequenceProgress::Waiting {
                                until_us: show_after.get(),
                            }));
                        }
                        PanelWork::Backlight
                    } else {
                        PanelWork::Draw
                    };
                    if !admit(work) {
                        return Ok(IdleStep::Deferred);
                    }
                    let starts_product_frame = first && panel.product_frame && !frame.has_written();
                    let step = panel
                        .step_with_frame(scratch, render)
                        .map_err(IdleError::Draw)?;
                    if starts_product_frame {
                        self.pending_patch = None;
                    }
                    if first && step == Step::Complete {
                        self.show_after_us = None;
                        self.activity_us = now_us;
                        self.wake_requested = false;
                    }
                    Ok(IdleStep::Draw(step))
                }
            },
            None => Err(IdleError::Draw(PanelError::RecoveryRequired)),
        }
    }

    fn start<S>(
        &mut self,
        wake: bool,
        admit: impl FnOnce(PanelWork) -> bool,
    ) -> Result<IdleStep, IdleError<B::Error, F, S>> {
        if !admit(PanelWork::Backlight) {
            return Ok(IdleStep::Deferred);
        }
        let Some(State::Panel(panel)) = self.state.take() else {
            return Err(IdleError::Draw(PanelError::RecoveryRequired));
        };
        let started = if wake {
            panel.into_wake(self.wake)
        } else {
            panel.into_sleep(self.sleep)
        };
        match started {
            Ok(transition) => {
                self.state = Some(State::Transition(transition));
                Ok(IdleStep::TransitionStarted)
            }
            Err((panel, error)) => {
                self.state = Some(State::Panel(panel));
                Err(IdleError::Control(error))
            }
        }
    }

    /// Reclaim board resources. An incomplete transition leaves the panel faulted.
    #[must_use]
    pub fn into_panel(self) -> Option<BacklitPanel<B, L>> {
        self.state.map(|state| match state {
            State::Panel(panel) => panel,
            State::Transition(transition) => transition.into_panel(),
        })
    }
}
