//! Board-owned backlight and display sequence for the RGB565 probe.

use core::{
    convert::Infallible,
    fmt,
    num::{NonZeroU8, NonZeroU16},
};
use moteframe_core::{DelayMs, Dimensions, Display, DisplayBus, Rect};
use moteframe_display::{
    CommandSequence, DcsDisplay, Error, InitStep, OwnedCommandSequence, Rgb565, SequenceError,
    SequenceProgress,
};

use super::{Cursor, DrawError, SetupError, Step};

mod idle;
pub use idle::{IdleError, IdlePanel, IdleStep, PanelPowerState, PanelWork};

/// Panel qualification operation failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PanelError<E, L, S = Infallible> {
    /// The panel dimensions or patch are invalid.
    Geometry(SetupError),
    /// The operation is unavailable in the current phase.
    State,
    /// The pending segment needs at least one pixel of scratch.
    EmptyScratch,
    /// The pending product drawing requires its renderer.
    FrameRequired,
    /// The first-frame renderer failed. The segment was discarded with the light off.
    Frame(S),
    /// The product patch renderer failed before its next segment was written.
    Patch {
        /// Original renderer error.
        error: S,
        /// At least one earlier segment changed the display. Recovery is required.
        partially_drawn: bool,
        /// Error from closing the backlight after a partial update, if any.
        backlight_off: Option<L>,
    },
    /// Reclaim and recover the board resources before using them again.
    RecoveryRequired,
    /// Display transfer failed.
    Display {
        /// Original display error.
        error: Error<E>,
        /// Error from attempting to turn off the backlight, if any.
        backlight_off: Option<L>,
    },
    /// Board backlight control failed.
    Backlight {
        /// Original backlight error.
        error: L,
        /// Error from attempting to turn off the backlight, if any.
        backlight_off: Option<L>,
    },
}

#[derive(Debug)]
enum Phase {
    Off,
    Drawing { frame: Cursor, first: bool },
    Visible,
    Faulted,
}

/// Exclusive wake or sleep transition with the backlight already turned off.
///
/// Dropping it before completion leaves the panel requiring board recovery.
#[derive(Debug)]
#[must_use]
pub struct PanelTransition<'panel, 'steps, B> {
    sequence: CommandSequence<'panel, 'steps, B>,
    phase: &'panel mut Phase,
    next: Option<Phase>,
}

impl<B: DisplayBus> PanelTransition<'_, '_, B> {
    /// Execute at most one admitted command or check its settling deadline.
    /// A completed wake queues the first frame. A completed sleep stays dark.
    ///
    /// # Errors
    /// Forwards the first clock or bus error and leaves the panel faulted.
    pub fn step(
        &mut self,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        let progress = self.sequence.step(now_us, allow_command)?;
        if progress == SequenceProgress::Complete
            && let Some(next) = self.next.take()
        {
            *self.phase = next;
        }
        Ok(progress)
    }
}

/// Wake or sleep transition with the display and backlight resources by value.
/// Keep this state in the board callback while other work runs between steps.
#[must_use]
pub struct OwnedPanelTransition<'steps, B, L> {
    sequence: OwnedCommandSequence<'steps, B>,
    backlight: L,
    brightness: NonZeroU8,
    product_frame: bool,
    next: Phase,
}

impl<B, L> fmt::Debug for OwnedPanelTransition<'_, B, L> {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("OwnedPanelTransition")
            .field("sequence", &self.sequence)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl<'steps, B: DisplayBus, L> OwnedPanelTransition<'steps, B, L> {
    /// Run at most one admitted command or check a settling deadline.
    /// # Errors
    /// A clock or command error leaves the panel requiring recovery.
    pub fn step(
        &mut self,
        now_us: u64,
        allow_command: impl FnOnce() -> bool,
    ) -> Result<SequenceProgress, SequenceError<B::Error>> {
        self.sequence.step(now_us, allow_command)
    }

    /// Recover the panel for drawing, sleep or an explicit recovery.
    /// Reclaiming it before successful completion leaves it dark and faulted.
    #[must_use]
    pub fn into_panel(self) -> BacklitPanel<B, L> {
        let phase = if self.sequence.is_complete() {
            self.next
        } else {
            Phase::Faulted
        };
        BacklitPanel {
            display: self.sequence.into_display(),
            backlight: self.backlight,
            brightness: self.brightness,
            product_frame: self.product_frame,
            phase,
        }
    }
}

/// Owns the initialized-panel sequence, first-frame cursor and backlight control.
///
/// The board configures the backlight initially off and supplies the panel's
/// initialization/sleep steps and a synchronous brightness setter. Level zero
/// disables the light. The board maps levels 1–255 to GPIO or PWM, and owns
/// power, reset, and recovery of the transport. Poll draw segments from the
/// owning loop or task. Schedule the synchronous wake/sleep sequences when the
/// board can accommodate their commands and delays.
pub struct BacklitPanel<B, L> {
    display: DcsDisplay<B>,
    backlight: L,
    brightness: NonZeroU8,
    product_frame: bool,
    phase: Phase,
}

impl<B, L> fmt::Debug for BacklitPanel<B, L> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BacklitPanel")
            .field("phase", &self.phase)
            .field("brightness", &self.brightness)
            .finish_non_exhaustive()
    }
}

type TransitionResult<'steps, B, L, F> = Result<
    OwnedPanelTransition<'steps, B, L>,
    (BacklitPanel<B, L>, PanelError<<B as DisplayBus>::Error, F>),
>;

impl<B: DisplayBus, L: FnMut(u8) -> Result<(), F>, F> BacklitPanel<B, L> {
    /// Store the board resources and use test bars as the first frame.
    #[must_use]
    pub const fn new(display: DcsDisplay<B>, backlight: L, brightness: NonZeroU8) -> Self {
        Self::with_frame_source(display, backlight, brightness, false)
    }

    /// Store the board resources and use caller pixels as the first frame.
    ///
    /// Draw each full frame following a wake using [Self::step_with_frame].
    #[must_use]
    pub const fn new_with_product_frame(
        display: DcsDisplay<B>,
        backlight: L,
        brightness: NonZeroU8,
    ) -> Self {
        Self::with_frame_source(display, backlight, brightness, true)
    }

    const fn with_frame_source(
        display: DcsDisplay<B>,
        backlight: L,
        brightness: NonZeroU8,
        product_frame: bool,
    ) -> Self {
        Self {
            display,
            backlight,
            brightness,
            product_frame,
            phase: Phase::Off,
        }
    }

    /// Initialize or wake the display with the light off, then queue a full frame.
    ///
    /// # Errors
    /// Requires the off phase and valid geometry. Backlight or bus errors
    /// latch a fault and require explicit board recovery.
    pub fn wake(
        &mut self,
        sequence: &[InitStep<'_>],
        delay: &mut impl DelayMs,
    ) -> Result<(), PanelError<B::Error, F>> {
        let frame = self.prepare_wake()?;
        let result = self.display.initialize(sequence, delay);
        self.after_dark_sequence(result)?;
        self.phase = Phase::Drawing { frame, first: true };
        Ok(())
    }

    /// Turn the light off before sending sleep commands. Discard pending drawing.
    ///
    /// # Errors
    /// A fault requires explicit board recovery. If switching the light off
    /// fails, sleep commands are skipped. A bus error also latches a fault.
    pub fn sleep(
        &mut self,
        sequence: &[InitStep<'_>],
        delay: &mut impl DelayMs,
    ) -> Result<(), PanelError<B::Error, F>> {
        if !self.prepare_sleep()? {
            return Ok(());
        }
        let result = self.display.suspend(sequence, delay);
        self.after_dark_sequence(result)?;
        self.phase = Phase::Off;
        Ok(())
    }

    /// Turn the backlight off and begin a wake that can yield between steps.
    ///
    /// # Errors
    /// Requires the off phase and valid geometry. An error turning the light
    /// off latches a fault and leaves the display bus untouched.
    pub fn begin_wake<'panel, 'steps>(
        &'panel mut self,
        steps: &'steps [InitStep<'steps>],
    ) -> Result<PanelTransition<'panel, 'steps, B>, PanelError<B::Error, F>> {
        let frame = self.prepare_wake()?;
        self.phase = Phase::Faulted;
        Ok(PanelTransition {
            sequence: self.display.begin_initialize(steps),
            phase: &mut self.phase,
            next: Some(Phase::Drawing { frame, first: true }),
        })
    }

    /// Turn the backlight off and begin incremental sleep, discarding drawing.
    /// Returns `None` when already off.
    ///
    /// # Errors
    /// Rejects a faulted panel. An error turning the backlight off latches a
    /// fault and leaves the display bus untouched.
    pub fn begin_sleep<'panel, 'steps>(
        &'panel mut self,
        steps: &'steps [InitStep<'steps>],
    ) -> Result<Option<PanelTransition<'panel, 'steps, B>>, PanelError<B::Error, F>> {
        if !self.prepare_sleep()? {
            return Ok(None);
        }
        self.phase = Phase::Faulted;
        let sequence = self
            .display
            .begin_suspend(steps)
            .map_err(|error| PanelError::Display {
                error,
                backlight_off: None,
            })?;
        Ok(Some(PanelTransition {
            sequence,
            phase: &mut self.phase,
            next: Some(Phase::Off),
        }))
    }

    /// Turn off the light and move an off panel into a wake transition.
    /// # Errors
    /// Returns the original panel ownership on validation or backlight failure.
    pub fn into_wake<'steps>(
        mut self,
        steps: &'steps [InitStep<'steps>],
    ) -> TransitionResult<'steps, B, L, F> {
        let frame = match self.prepare_wake() {
            Ok(frame) => frame,
            Err(error) => return Err((self, error)),
        };
        Ok(OwnedPanelTransition {
            sequence: self.display.into_initialize(steps),
            backlight: self.backlight,
            brightness: self.brightness,
            product_frame: self.product_frame,
            next: Phase::Drawing { frame, first: true },
        })
    }

    /// Turn off the light and move an active panel into a sleep transition.
    /// # Errors
    /// Returns the original panel ownership if off, faulted, or unable to turn
    /// off the light. A display validation failure leaves it dark and faulted.
    pub fn into_sleep<'steps>(
        mut self,
        steps: &'steps [InitStep<'steps>],
    ) -> TransitionResult<'steps, B, L, F> {
        match self.prepare_sleep() {
            Ok(true) => {}
            Ok(false) => return Err((self, PanelError::State)),
            Err(error) => return Err((self, error)),
        }
        let sequence = match self.display.into_suspend(steps) {
            Ok(sequence) => sequence,
            Err((display, error)) => {
                self.display = display;
                self.phase = Phase::Faulted;
                return Err((
                    self,
                    PanelError::Display {
                        error,
                        backlight_off: None,
                    },
                ));
            }
        };
        Ok(OwnedPanelTransition {
            sequence,
            backlight: self.backlight,
            brightness: self.brightness,
            product_frame: self.product_frame,
            next: Phase::Off,
        })
    }

    /// Set the light level now if visible, or defer it to the next complete frame.
    ///
    /// # Errors
    /// A board backlight error latches a fault and attempts to switch it off.
    pub fn set_brightness(&mut self, brightness: NonZeroU8) -> Result<(), PanelError<B::Error, F>> {
        match self.phase {
            Phase::Faulted => return Err(self.state_error()),
            Phase::Visible | Phase::Drawing { first: false, .. } => {
                self.apply_brightness(brightness)?;
            }
            _ => {}
        }
        self.brightness = brightness;
        Ok(())
    }

    /// Queue a local patch on a visible, idle panel.
    ///
    /// # Errors
    /// Rejects a busy, sleeping or faulted panel, or an invalid region.
    pub fn fill(&mut self, area: Rect, color: Rgb565) -> Result<(), PanelError<B::Error, F>> {
        self.queue_patch(|dimensions| Cursor::fill(dimensions, area, color))
    }

    /// Queue a caller-rendered patch on a visible, idle panel.
    ///
    /// Call [Self::step_with_frame] to supply pixels for the selected area.
    ///
    /// # Errors
    /// Rejects a busy, sleeping or faulted panel, or an invalid region.
    pub fn queue_product_patch(&mut self, area: Rect) -> Result<(), PanelError<B::Error, F>> {
        self.queue_patch(|dimensions| Cursor::product_patch(dimensions, area))
    }

    /// Queue a white test digit with a black background to clear the previous glyph.
    /// The 3 × 5 glyph uses the given origin and integer pixel scale.
    /// # Errors
    /// Rejects an invalid digit or off-screen region, or a panel that is busy,
    /// sleeping or faulted. A rejected request performs no display I/O.
    pub fn show_digit(
        &mut self,
        origin: (u16, u16),
        digit: u8,
        scale: NonZeroU16,
    ) -> Result<(), PanelError<B::Error, F>> {
        self.queue_patch(|dimensions| Cursor::digit(dimensions, origin, digit, scale))
    }

    fn queue_patch(
        &mut self,
        cursor: impl FnOnce(Dimensions) -> Result<Cursor, SetupError>,
    ) -> Result<(), PanelError<B::Error, F>> {
        if !matches!(self.phase, Phase::Visible) {
            return Err(self.state_error());
        }
        let frame = cursor(self.display.dimensions()).map_err(PanelError::Geometry)?;
        self.phase = Phase::Drawing {
            frame,
            first: false,
        };
        Ok(())
    }

    /// Draw one segment, or finish a frame and enable the backlight if needed.
    ///
    /// # Errors
    /// Empty scratch or a missing product renderer leaves the cursor intact.
    /// A display or backlight error attempts to switch the light off and
    /// requires explicit board recovery.
    pub fn step(&mut self, scratch: &mut [Rgb565]) -> Result<Step, PanelError<B::Error, F>> {
        self.step_rendered(scratch, |_, _| Err(DrawError::FrameRequired))
    }

    /// Draw one segment, filling it with caller pixels for a product frame or patch.
    ///
    /// Keep the source stable until the full frame completes. The callback
    /// must fill the entire supplied slice, including a final short segment.
    /// Budget the source read and display write together. Built-in drawings
    /// and completion steps do not call the renderer.
    ///
    /// # Errors
    /// A renderer error discards the segment without display I/O. A failed
    /// first frame stays dark. A patch that wrote no pixels leaves the panel
    /// visible and idle. A partially written patch attempts to turn the light
    /// off. A failed first frame or partial patch requires a full repaint.
    /// Other errors follow [Self::step].
    pub fn step_with_frame<S>(
        &mut self,
        scratch: &mut [Rgb565],
        render: impl FnOnce(Rect, &mut [Rgb565]) -> Result<(), S>,
    ) -> Result<Step, PanelError<B::Error, F, S>> {
        self.step_rendered(scratch, |rectangle, pixels| {
            render(rectangle, pixels).map_err(DrawError::Frame)
        })
    }

    fn step_rendered<S>(
        &mut self,
        scratch: &mut [Rgb565],
        render: impl FnOnce(Rect, &mut [Rgb565]) -> Result<(), DrawError<Error<B::Error>, S>>,
    ) -> Result<Step, PanelError<B::Error, F, S>> {
        let (frame, first) = match &mut self.phase {
            Phase::Drawing { frame, first } => (frame, *first),
            Phase::Visible => return Ok(Step::Complete),
            _ => return Err(self.state_error()),
        };
        match frame.step(&mut self.display, scratch, render) {
            Ok(Step::Complete) => {
                if first {
                    self.apply_brightness(self.brightness)?;
                }
                self.phase = Phase::Visible;
                Ok(Step::Complete)
            }
            Ok(written) => Ok(written),
            Err(DrawError::EmptyScratch) => Err(PanelError::EmptyScratch),
            Err(DrawError::FrameRequired) => Err(PanelError::FrameRequired),
            Err(DrawError::Frame(error)) => {
                if first {
                    self.phase = Phase::Faulted;
                    return Err(PanelError::Frame(error));
                }

                let partially_drawn = frame.has_written();
                let backlight_off = if partially_drawn {
                    self.phase = Phase::Faulted;
                    (self.backlight)(0).err()
                } else {
                    self.phase = Phase::Visible;
                    None
                };
                Err(PanelError::Patch {
                    error,
                    partially_drawn,
                    backlight_off,
                })
            }
            Err(DrawError::Display(error)) => {
                self.phase = Phase::Faulted;
                Err(PanelError::Display {
                    error,
                    backlight_off: (self.backlight)(0).err(),
                })
            }
            Err(DrawError::RecoveryRequired) => Err(PanelError::RecoveryRequired),
        }
    }

    /// Reclaim the resources without I/O. The board must verify the light is off
    /// and reset or replace a failed transport before starting another frame.
    #[must_use]
    pub fn into_parts(self) -> (DcsDisplay<B>, L) {
        (self.display, self.backlight)
    }

    fn prepare_wake(&mut self) -> Result<Cursor, PanelError<B::Error, F>> {
        if !matches!(self.phase, Phase::Off) {
            return Err(self.state_error());
        }
        let dimensions = self.display.dimensions();
        let frame = if self.product_frame {
            Cursor::product_frame(dimensions)
        } else {
            Cursor::bars(dimensions)
        }
        .map_err(PanelError::Geometry)?;
        self.turn_off()?;
        Ok(frame)
    }

    fn prepare_sleep(&mut self) -> Result<bool, PanelError<B::Error, F>> {
        match self.phase {
            Phase::Off => Ok(false),
            Phase::Faulted => Err(self.state_error()),
            _ => self.turn_off().map(|()| true),
        }
    }

    fn state_error<S>(&self) -> PanelError<B::Error, F, S> {
        if matches!(self.phase, Phase::Faulted) {
            PanelError::RecoveryRequired
        } else {
            PanelError::State
        }
    }

    fn after_dark_sequence(
        &mut self,
        result: Result<(), Error<B::Error>>,
    ) -> Result<(), PanelError<B::Error, F>> {
        result.map_err(|error| {
            self.phase = Phase::Faulted;
            PanelError::Display {
                error,
                backlight_off: None,
            }
        })
    }

    fn turn_off(&mut self) -> Result<(), PanelError<B::Error, F>> {
        (self.backlight)(0).map_err(|error| {
            self.phase = Phase::Faulted;
            PanelError::Backlight {
                error,
                backlight_off: None,
            }
        })
    }

    fn apply_brightness<S>(
        &mut self,
        brightness: NonZeroU8,
    ) -> Result<(), PanelError<B::Error, F, S>> {
        (self.backlight)(brightness.get()).map_err(|error| {
            self.phase = Phase::Faulted;
            PanelError::Backlight {
                error,
                backlight_off: (self.backlight)(0).err(),
            }
        })
    }
}
