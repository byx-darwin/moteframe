//! GPIO ownership for the bonded pads known to the pin planner.
//! Use one plan for all owners and serialize register updates across tasks and IRQs.
//! The application must keep the GPIO clock and debug policy stable while in use.
use super::{
    Error, Register as R, Registers, configure_input, configure_output, gpio_read, update,
    write_latch,
};
use crate::{Conflict, Pad, PinPlan};

const GATE: u32 = 1 << 20;

/// The SDK exposes only a pull-up enable bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pull {
    /// No internal pull.
    Floating,
    /// Internal pull-up.
    Up,
    /// Unsupported. Rejected before changing the pin.
    Down,
}

/// Software lifecycle. A failed readback does not establish the electrical level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Only the plan has changed.
    Reserved,
    /// GPIO input.
    Input,
    /// GPIO output.
    Output,
    /// Configuration or latch uncertain. Only explicit shutdown is allowed.
    Fault,
    /// Shutdown verified. The plan retains the reservation.
    Stopped,
    /// Shutdown uncertain. No further writes through this handle.
    RestoreFailed,
}

#[derive(Debug, Clone, Copy)]
struct DebugPad {
    direction: u32,
    pull: u32,
    high: bool,
}

/// A single reservation. Dropping it neither touches hardware nor frees the pad.
/// Call [`Self::stop`] before changing plans. Debug reuse can disconnect a debugger.
#[derive(Debug)]
pub struct Pin {
    pad: Pad,
    state: State,
    saved: Option<DebugPad>,
}

impl Pin {
    /// Reserve an application pad without bus access.
    /// # Errors
    /// Fails on a protected or occupied pad. PA9 requires a card supply that
    /// this driver cannot verify. Before claiming PD6 the board owner must
    /// confirm an idle MSR front end and no other owner of this signal.
    pub fn claim(plan: &mut PinPlan, pad: Pad) -> Result<Self, Conflict> {
        if pad == Pad::Pa9 {
            return Err(Conflict::Pad(pad));
        }
        plan.reserve_pad(pad)?;
        Ok(Self {
            pad,
            state: State::Reserved,
            saved: None,
        })
    }

    /// Last verified mode or failure.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    fn available(&self) -> Result<(), Error> {
        match self.state {
            State::Fault | State::RestoreFailed => Err(Error::RecoveryRequired),
            State::Stopped => Err(Error::InvalidConfig),
            _ => Ok(()),
        }
    }

    // Never take over PD6 from MSR, UART1 flow control or the I2C alternate.
    fn can_use_msr_pad(&self, io: &mut impl Registers) -> bool {
        self.pad != Pad::Pd6 || io.read(R::Alt(super::Port::D)) & (3 << 12) == 1 << 12
    }

    fn begin(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.available()?;
        if io.read(R::Gate) & GATE == 0
            && (self.state != State::Reserved || update(io, R::Gate, GATE, GATE).is_err())
        {
            self.state = State::Fault;
            return Err(Error::Readback);
        }
        if !self.can_use_msr_pad(io) {
            if self.state == State::Reserved {
                return Err(Error::InvalidConfig);
            }
            self.state = State::Fault;
            return Err(Error::Readback);
        }
        if self.pad.is_jtag() && self.saved.is_none() {
            let (port, pin) = self.pad.gpio();
            let bit = 1 << pin;
            if io.read(R::Alt(port)) & (3 << (2 * pin)) != 0 {
                return Err(Error::InvalidConfig);
            }
            self.saved = Some(DebugPad {
                direction: io.read(R::Direction(port)) & bit,
                pull: io.read(R::Pull(port)) & bit,
                high: io.read(R::Data(port)) & bit != 0,
            });
        }
        self.state = State::Fault;
        Ok(())
    }

    /// Disable drive before changing the pull and routing GPIO.
    /// # Errors
    /// Rejects pull-down, invalid state, unknown debug mux or failed readback.
    pub fn input(&mut self, io: &mut impl Registers, pull: Pull) -> Result<(), Error> {
        if pull == Pull::Down {
            return Err(Error::InvalidConfig);
        }
        self.begin(io)?;
        let (port, pin) = self.pad.gpio();
        configure_input(io, port, pin, pull == Pull::Up)?;
        self.state = State::Input;
        Ok(())
    }

    /// Preload the caller's inactive level while drive is disabled.
    /// # Errors
    /// Rejects invalid state, unknown debug mux or failed readback.
    pub fn output(&mut self, io: &mut impl Registers, inactive_high: bool) -> Result<(), Error> {
        self.begin(io)?;
        let (port, pin) = self.pad.gpio();
        configure_output(io, port, pin, inactive_high)?;
        self.state = State::Output;
        Ok(())
    }

    fn active(&mut self, io: &mut impl Registers, output: bool) -> Result<(), Error> {
        self.available()?;
        if self.state != State::Output && (output || self.state != State::Input) {
            return Err(Error::InvalidConfig);
        }
        let (port, pin) = self.pad.gpio();
        let input = self.state == State::Input;
        if io.read(R::Gate) & GATE == 0
            || io.read(R::Alt(port)) & (3 << (2 * pin)) != 1 << (2 * pin)
            || (io.read(R::Direction(port)) & (1 << pin) != 0) != input
        {
            self.state = State::Fault;
            return Err(Error::Readback);
        }
        Ok(())
    }

    /// Set a new output level. The latch is distinct from the physical input.
    /// # Errors
    /// Rejects other modes, clock loss or failed latch readback.
    pub fn write(&mut self, io: &mut impl Registers, high: bool) -> Result<(), Error> {
        self.active(io, true)?;
        let (port, pin) = self.pad.gpio();
        self.state = State::Fault;
        write_latch(io, port, pin, high)?;
        self.state = State::Output;
        Ok(())
    }

    /// Sample the pad in either active mode.
    /// # Errors
    /// Rejects an inactive pin or clock loss.
    pub fn read(&mut self, io: &mut impl Registers) -> Result<bool, Error> {
        self.active(io, false)?;
        let (port, pin) = self.pad.gpio();
        gpio_read(io, port, pin)
    }

    /// Read the programmed output latch.
    /// # Errors
    /// Rejects other modes or clock loss.
    pub fn latch(&mut self, io: &mut impl Registers) -> Result<bool, Error> {
        self.active(io, true)?;
        let (port, pin) = self.pad.gpio();
        Ok(io.read(R::Data(port)) & (1 << pin) != 0)
    }

    /// Float an ordinary pin. Restore ALT0 and saved bits on a borrowed debug pad.
    /// This does not change debug policy or guarantee debugger reconnection.
    /// # Errors
    /// Rejects an untouched reservation. A failed shutdown is terminal.
    pub fn stop(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        match self.state {
            State::Stopped => return Ok(()),
            State::Reserved => return Err(Error::InvalidConfig),
            State::RestoreFailed => return Err(Error::RecoveryRequired),
            _ => {}
        }
        self.state = State::RestoreFailed;
        if io.read(R::Gate) & GATE == 0 || !self.can_use_msr_pad(io) {
            return Err(Error::Readback);
        }
        let (port, pin) = self.pad.gpio();
        if self.pad.is_jtag() {
            let saved = self.saved.ok_or(Error::RecoveryRequired)?;
            let bit = 1 << pin;
            update(io, R::Direction(port), bit, bit)?;
            update(io, R::Alt(port), 3 << (2 * pin), 0)?;
            update(io, R::Pull(port), bit, saved.pull)?;
            write_latch(io, port, pin, saved.high)?;
            update(io, R::Direction(port), bit, saved.direction)?;
        } else {
            configure_input(io, port, pin, false)?;
        }
        self.state = State::Stopped;
        Ok(())
    }
}
