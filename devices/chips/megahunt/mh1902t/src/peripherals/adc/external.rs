//! Exclusive, polled ADC0 loans on PC4 (TCK) or PC5. Serialize the plan,
//! GPIOC edits, ADC0 and its gate across all backends, including VBAT.
//! The caller owns the GPIO clock, the analog source and debug recovery.
//! Releasing the loan restores pin configuration, not debugger connectivity.

use super::{CONTROL, FIFO, GATE, REF, SAMPLE, STATUS, STOP, calibration, read_sample};
use crate::{
    Conflict, Pad, PinPlan,
    peripherals::{Error, Port::C, Register as R, Registers, reg, update},
};
use core::fmt;

const GPIO: u32 = 1 << 20;
const TRIGGER: R = reg(0x4001_d810);
const CONFIG: u32 = 0x17f;
const IRQ: u32 = 1 << 5;

/// External 10-bit ADC0 inputs. Both use ALT2 and the 0 to 1.2 V range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Channel {
    /// Requires explicit debug reuse and ALT0 at handoff.
    Pc4 = 4,
    /// Requires an idle ALT1 GPIO input at handoff.
    Pc5 = 5,
}

impl Channel {
    fn pad(self) -> Pad {
        match self {
            Self::Pc4 => Pad::Pc4,
            Self::Pc5 => Pad::Pc5,
        }
    }

    fn bit(self) -> u32 {
        1 << self as u8
    }

    fn field(self, value: u32) -> u32 {
        value << (2 * self as u8)
    }

    fn original(self) -> u32 {
        self.field(u32::from(self == Self::Pc5))
    }
}

/// Acquisition preserves the first error and reports whether rollback succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireError {
    /// Protected or already assigned pad.
    Conflict(Conflict),
    /// A previous loan has not been safely released.
    Busy,
    /// Rejected before takeover or successfully rolled back.
    Setup(Error),
    /// Restoration uncertain. Retain both reservations until system recovery.
    Isolated(Error),
}

/// An unreleased or forgotten handle retains its plan reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The analog route has been verified.
    Ready,
    /// Conversion failed but ADC0 stopped. Release before acquiring again.
    Fault,
    /// Pin restored and reservations returned.
    Released,
    /// Idle or restoration uncertain. No further writes through this handle.
    Isolated,
}

/// One external input and the shared converter. Explicitly call [`Self::release`].
/// Dropping the handle cannot perform or prove recovery.
#[must_use]
pub struct External<'a, I> {
    plan: &'a mut PinPlan,
    io: &'a mut I,
    channel: Channel,
    direction: u32,
    pull: u32,
    state: State,
}

impl<I> fmt::Debug for External<'_, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("External")
            .field("channel", &self.channel)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

fn quiescent(io: &mut impl Registers) -> bool {
    io.read(CONTROL) & (SAMPLE | STOP | IRQ) == STOP && io.read(FIFO) & 5 == 0
}

fn idle(io: &mut impl Registers) -> bool {
    io.read(R::Gate) & GATE == 0 || quiescent(io)
}

impl<'a, I: Registers> External<'a, I> {
    /// Borrow a pad and ADC0. Keep GPIO clocked and this pin's EXTI disabled.
    /// An already clocked ADC0 must be stopped, without IRQ or FIFO users.
    /// Each sample resets ADC0, so callers cannot retain ADC configuration.
    /// # Errors
    /// See [`AcquireError`]. No other pin is remapped.
    pub fn acquire(
        plan: &'a mut PinPlan,
        io: &'a mut I,
        channel: Channel,
    ) -> Result<Self, AcquireError> {
        if plan.external_adc {
            return Err(AcquireError::Busy);
        }
        let mut next = PinPlan { ..*plan };
        next.reserve_pad(channel.pad())
            .map_err(AcquireError::Conflict)?;
        if io.read(R::Gate) & GPIO == 0
            || io.read(TRIGGER) & channel.field(3) != 0
            || io.read(R::Alt(C)) & channel.field(3) != channel.original()
            || !idle(io)
        {
            return Err(AcquireError::Setup(Error::InvalidConfig));
        }
        let bit = channel.bit();
        let direction = io.read(R::Direction(C)) & bit;
        if channel == Channel::Pc5 && direction == 0 {
            return Err(AcquireError::Setup(Error::InvalidConfig));
        }
        let pull = io.read(R::Pull(C)) & bit;
        next.external_adc = true;
        *plan = next;
        let mut loan = Self {
            plan,
            io,
            channel,
            direction,
            pull,
            state: State::Ready,
        };
        if let Err(error) = loan.route() {
            if loan.restore().is_err() {
                return Err(AcquireError::Isolated(error));
            }
            return Err(AcquireError::Setup(error));
        }
        Ok(loan)
    }

    /// Last verified state, including cleanup failure after a timeout.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    fn route(&mut self) -> Result<(), Error> {
        let ch = self.channel;
        update(self.io, R::Direction(C), ch.bit(), ch.bit())?;
        update(self.io, R::Pull(C), ch.bit(), 0)?;
        update(self.io, R::Alt(C), ch.field(3), ch.field(2))?;
        self.check_route()
    }

    fn check_route(&mut self) -> Result<(), Error> {
        let ch = self.channel;
        if self.io.read(R::Gate) & GPIO == 0
            || self.io.read(TRIGGER) & ch.field(3) != 0
            || self.io.read(R::Alt(C)) & ch.field(3) != ch.field(2)
            || self.io.read(R::Direction(C)) & ch.bit() == 0
            || self.io.read(R::Pull(C)) & ch.bit() != 0
        {
            return Err(Error::Readback);
        }
        Ok(())
    }

    /// One 125K conversion, in offset-corrected codes saturated to 0..=1023.
    /// The nonzero budget bounds completion polls, not wall-clock time.
    /// # Errors
    /// The first failure wins. Check [`Self::state`] for an unconfirmed stop.
    /// A zero budget makes no bus access and does not consume the loan.
    pub fn sample(&mut self, budget: u32) -> Result<u16, Error> {
        match self.state {
            State::Ready if budget != 0 => {}
            State::Ready | State::Released => return Err(Error::InvalidConfig),
            _ => return Err(Error::RecoveryRequired),
        }
        self.state = State::Isolated;
        self.check_route()?;
        if !idle(self.io) {
            return Err(Error::Readback);
        }
        let gated = self.io.read(R::Gate) & GATE == 0;
        if gated {
            update(self.io, R::Gate, GATE, GATE)?;
        }
        let result = self.convert(budget);
        let cleanup = self.stop(gated).and_then(|()| self.check_route());
        if let Err(error) = cleanup {
            return result.and(Err(error));
        }
        self.state = if result.is_ok() {
            State::Ready
        } else {
            State::Fault
        };
        result
    }

    fn convert(&mut self, budget: u32) -> Result<u16, Error> {
        self.io.write(R::Reset, GATE);
        // Establish IRQ-free polling before any calibration failure can unwind.
        update(self.io, FIFO, 5, 0)?;
        let (trim, offset) = calibration(self.io);
        if calibration(self.io) != (trim, offset) {
            return Err(Error::Readback);
        }
        let mode = (3 << 3) | self.channel as u32;
        update(self.io, REF, 63, trim)?;
        update(self.io, CONTROL, CONFIG, STOP | mode)?;
        if self.io.read(STATUS) & 3 != 0 {
            return Err(Error::Transfer);
        }
        let base = self.io.read(CONTROL);
        if base & CONFIG != mode | STOP {
            return Err(Error::Readback);
        }
        self.io.write(CONTROL, base | SAMPLE);
        if self.io.read(CONTROL) & CONFIG != mode | STOP | SAMPLE {
            return Err(Error::Readback);
        }
        if self.io.read(STATUS) & 3 != 0 {
            return Err(Error::Transfer);
        }
        self.io.write(CONTROL, (base | SAMPLE) & !STOP);
        let code = read_sample(self.io, budget, offset, mode)?;
        if self.io.read(R::Gate) & GATE == 0
            || self.io.read(CONTROL) & CONFIG != mode | SAMPLE
            || self.io.read(REF) & 63 != trim
            || self.io.read(FIFO) & 5 != 0
        {
            return Err(Error::Readback);
        }
        Ok(code)
    }

    // Match ADC_StartCmd(DISABLE): disable sampling before asserting STOP.
    fn stop(&mut self, gated: bool) -> Result<(), Error> {
        if self.io.read(R::Gate) & GATE == 0 {
            return Err(Error::Readback);
        }
        let control = self.io.read(CONTROL);
        let cleared = control & SAMPLE == 0 || update(self.io, CONTROL, SAMPLE, 0).is_ok();
        // STOP is an independent request. Preserve even a stuck SAMPLE bit
        // rather than repeating the failed clear.
        if control & STOP == 0 {
            update(self.io, CONTROL, STOP, STOP)?;
        }
        // A disabled gate alone cannot prove that an unexpected IRQ or FIFO
        // user has stopped. Leave power and the reservation intact on error.
        if !cleared || self.io.read(R::Gate) & GATE == 0 || !quiescent(self.io) {
            return Err(Error::Readback);
        }
        if gated {
            update(self.io, R::Gate, GATE, 0)?;
        }
        Ok(())
    }

    /// Verify quiescence, restore mux, pull and direction, then return both
    /// reservations. A released handle cannot affect a later reservation.
    /// # Errors
    /// Lost ownership or failed restoration isolates the loan until reset.
    pub fn release(&mut self) -> Result<(), Error> {
        match self.state {
            State::Released => return Ok(()),
            State::Isolated => return Err(Error::RecoveryRequired),
            State::Ready | State::Fault => {}
        }
        self.state = State::Isolated;
        self.check_route()?;
        self.restore()
    }

    fn restore(&mut self) -> Result<(), Error> {
        let ch = self.channel;
        if self.io.read(R::Gate) & GPIO == 0
            || !idle(self.io)
            || self.io.read(TRIGGER) & ch.field(3) != 0
        {
            return Err(Error::Readback);
        }
        let alt = self.io.read(R::Alt(C)) & ch.field(3);
        if alt != ch.field(2) && alt != ch.original() {
            return Err(Error::Readback);
        }
        if alt != ch.original() {
            update(self.io, R::Alt(C), ch.field(3), ch.original())?;
        }
        if self.io.read(R::Pull(C)) & ch.bit() != self.pull {
            update(self.io, R::Pull(C), ch.bit(), self.pull)?;
        }
        if self.io.read(R::Direction(C)) & ch.bit() != self.direction {
            update(self.io, R::Direction(C), ch.bit(), self.direction)?;
        }
        if self.io.read(R::Gate) & GPIO == 0
            || self.io.read(R::Alt(C)) & ch.field(3) != ch.original()
            || self.io.read(R::Direction(C)) & ch.bit() != self.direction
            || self.io.read(R::Pull(C)) & ch.bit() != self.pull
            || self.io.read(TRIGGER) & ch.field(3) != 0
        {
            return Err(Error::Readback);
        }
        self.plan.pads &= !(1_u64 << ch.pad() as u8);
        self.plan.external_adc = false;
        self.state = State::Released;
        Ok(())
    }
}
