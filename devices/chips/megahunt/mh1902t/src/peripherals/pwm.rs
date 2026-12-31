//! TIMM0 channel 4 on PA4 and channel 2 on PA2. Channel 0 belongs to the heartbeat.
use super::{Clocks, Error, Port, Register as R, Registers, reg, update};
use crate::{Conflict, PinPlan, Route};
const CONTROL: R = reg(0x4001_3058);
const LOW: R = reg(0x4001_3050);
const HIGH: R = reg(0x4001_30c0);

fn loads(total: u32, duty: u16) -> Result<(u32, u32), Error> {
    if !(1..1000).contains(&duty) {
        return Err(Error::InvalidConfig);
    }
    let high = u32::try_from(u64::from(total) * u64::from(duty) / 1000)
        .map_err(|_| Error::InvalidConfig)?;
    if high == 0 || high >= total {
        return Err(Error::InvalidConfig);
    }
    // Countdown includes zero in each phase.
    Ok((total - high - 1, high - 1))
}

/// Start active-high PWM on an exclusively reserved PA4 and timer 4.
/// Duty is in thousandths, with both phases at least one PCLK cycle.
/// # Errors
/// Invalid parameters cause no writes. Reject failed configuration readback.
pub fn start(io: &mut impl Registers, c: Clocks, hz: u32, duty: u16) -> Result<(), Error> {
    let total = (c.bus_ms * 1000)
        .checked_div(hz)
        .ok_or(Error::InvalidConfig)?;
    let (low_load, high_load) = loads(total, duty)?;
    let mask = (1 << 21) | (1 << 20);
    update(io, R::Gate, mask, mask)?;
    stop(io)?;
    io.write(LOW, low_load);
    io.write(HIGH, high_load);
    if io.read(LOW) != low_load || io.read(HIGH) != high_load {
        return Err(Error::Readback);
    }
    update(io, R::Alt(Port::A), 3 << 8, 2 << 8)?;
    // Periodic mode, masked interrupt, PWM enabled.
    io.write_output(CONTROL, 15);
    if io.read(CONTROL) & 63 != 15 {
        io.write_output(CONTROL, 0);
        return Err(Error::Readback);
    }
    Ok(())
}
/// Stop channel 4 without changing pin ownership or resetting TIMM0.
/// # Errors
/// Returns a readback error if the timer cannot be stopped.
pub fn stop(io: &mut impl Registers) -> Result<(), Error> {
    if io.read(R::Gate) & (1 << 21) == 0 {
        return Err(Error::Readback);
    }
    io.write_output(CONTROL, 0);
    check_stopped(io)
}

/// Verify an earlier stop attempt without repeating an uncertain write.
/// # Errors
/// The channel still reports enabled.
pub fn check_stopped(io: &mut impl Registers) -> Result<(), Error> {
    if io.read(R::Gate) & (1 << 21) == 0 || io.read(CONTROL) & 1 != 0 {
        return Err(Error::Readback);
    }
    Ok(())
}

const STOP_MASKED: u32 = 1 << 2;
const CTRL2: R = reg(0x4001_3030);
const LOW2: R = reg(0x4001_3028);
const HIGH2: R = reg(0x4001_30b8);
const GPIO: u32 = 1 << 20;
const TIMER: u32 = 1 << 21;
const MUX: u32 = 3 << 4;
const ALT2: u32 = 2 << 4;

/// Last verified channel and pad state. The plan retains both reservations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pwm2State {
    /// No output requested yet.
    Reserved,
    /// Active-high PWM on PA2.
    Running {
        /// Number of PCLK cycles per period.
        period_ticks: u32,
    },
    /// Channel disabled and PA2 configured for push-pull low.
    Stopped,
    /// A readback failed. Retain ownership until reset.
    Fault {
        /// The timer enable bit was observed clear.
        timer_stopped: bool,
        /// PA2 GPIO isolation and low latch were verified.
        pin_isolated: bool,
    },
}

/// Independent register observations. A missing clock yields no evidence.
/// A low latch does not prove the physical output voltage or load state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pwm2Readback {
    /// Low six control bits. Bit 0 enables the timer and bit 2 masks its IRQ.
    pub control: Option<u32>,
    /// GPIO selected, driving with no pull-up and a low latch.
    pub pa2_low: Option<bool>,
    /// PB2 also routed to this timer output.
    pub pb2_pwm2: Option<bool>,
}

/// Static ownership of PA2 and TIMM0 channel 2. Serialize GPIO and clock
/// register updates. The caller must enable GPIO and TIMM0 clocks and finish
/// timer initialization before calling start. This driver never gates the block.
/// Dropping this handle never stops hardware or releases the reservations.
#[derive(Debug)]
pub struct Pwm2 {
    state: Pwm2State,
}

impl Pwm2 {
    /// Reserve PA2 and channel 2 together without touching PB2.
    /// # Errors
    /// Returns the original pad or channel conflict without changing the plan.
    pub fn claim(plan: &mut PinPlan) -> Result<Self, Conflict> {
        plan.reserve(Route::Pwm2Pa2)?;
        Ok(Self {
            state: Pwm2State::Reserved,
        })
    }

    /// Inspect the last operation without touching hardware.
    #[must_use]
    pub const fn state(&self) -> Pwm2State {
        self.state
    }

    /// Start an exact integer-Hz PWM. Duty is high time in thousandths,
    /// rounded down to PCLK cycles. Both phases must last at least one cycle.
    /// # Errors
    /// Invalid parameters and active routes are rejected before taking over
    /// the channel. A failed readback locks the handle until reset.
    pub fn start(
        &mut self,
        io: &mut impl Registers,
        c: Clocks,
        hz: u32,
        duty: u16,
    ) -> Result<(), Error> {
        match self.state {
            Pwm2State::Reserved | Pwm2State::Stopped => {}
            Pwm2State::Fault { .. } => return Err(Error::RecoveryRequired),
            Pwm2State::Running { .. } => return Err(Error::InvalidConfig),
        }
        let bus = c.bus_ms * 1000;
        if hz == 0 || !bus.is_multiple_of(hz) {
            return Err(Error::InvalidConfig);
        }
        let ticks = bus / hz;
        let phases = loads(ticks, duty)?;
        // The shared timer can retain an enabled channel while gated.
        // Only the boot owner may unmask its clock and reset the whole block.
        if io.read(R::Gate) & (GPIO | TIMER) != GPIO | TIMER
            || io.read(CTRL2) & 1 != 0
            || io.read(R::Alt(Port::B)) & MUX == ALT2
        {
            return Err(Error::InvalidConfig);
        }
        if !isolate(io) {
            return self.fault(io);
        }
        self.program(io, ticks, phases)
    }

    /// Stop and isolate PA2 before updating duty in thousandths. An update
    /// interrupts the waveform and restarts its phase.
    /// # Errors
    /// Rejects invalid duty before writes. A readback failure locks the handle.
    pub fn set_duty(&mut self, io: &mut impl Registers, duty: u16) -> Result<(), Error> {
        let ticks = match self.state {
            Pwm2State::Running { period_ticks } => period_ticks,
            Pwm2State::Fault { .. } => return Err(Error::RecoveryRequired),
            _ => return Err(Error::InvalidConfig),
        };
        let phases = loads(ticks, duty)?;
        self.stop(io)?;
        self.program(io, ticks, phases)
    }

    /// Sample both domains without changing the handle or retrying any write.
    /// This remains available after a fault.
    pub fn readback(&self, io: &mut impl Registers) -> Pwm2Readback {
        let gates = io.read(R::Gate);
        let gpio = gates & GPIO != 0;
        Pwm2Readback {
            control: (gates & TIMER != 0).then(|| io.read(CTRL2) & 63),
            pa2_low: gpio.then(|| {
                io.read(R::Alt(Port::A)) & MUX == 1 << 4
                    && io.read(R::Direction(Port::A)) & 4 == 0
                    && io.read(R::Pull(Port::A)) & 4 == 0
                    && io.read(R::Data(Port::A)) & 4 == 0
            }),
            pb2_pwm2: gpio.then(|| io.read(R::Alt(Port::B)) & MUX == ALT2),
        }
    }

    /// Disable only channel 2 and isolate PA2 low even if the timer is stuck.
    /// May be called directly after claim with the shared clocks enabled.
    /// This explicitly takes ownership of channel 2 without starting a pulse.
    /// # Errors
    /// A failed stop retains both results in the fault state. Repeated calls
    /// never retry uncertain writes.
    pub fn stop(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        let isolated = match self.state {
            Pwm2State::Fault { .. } => return Err(Error::RecoveryRequired),
            Pwm2State::Stopped => true, // Verify again, without repeating writes.
            Pwm2State::Reserved | Pwm2State::Running { .. } => {
                let gates = io.read(R::Gate);
                if gates & TIMER != 0 {
                    io.write_output(CTRL2, STOP_MASKED);
                }
                gates & GPIO != 0 && isolate(io)
            }
        };
        let status = self.readback(io);
        if isolated
            && status.control == Some(STOP_MASKED)
            && status.pa2_low == Some(true)
            && status.pb2_pwm2 == Some(false)
        {
            self.state = Pwm2State::Stopped;
            return Ok(());
        }
        self.record_fault(status)
    }

    fn program(
        &mut self,
        io: &mut impl Registers,
        ticks: u32,
        (low, high): (u32, u32),
    ) -> Result<(), Error> {
        // Periodic, masked, PWM enabled, counter stopped. Program the two
        // phases separately while the pin is disconnected from the timer.
        io.write(CTRL2, 14);
        if io.read(CTRL2) & 63 != 14 {
            io.write_output(CTRL2, STOP_MASKED);
            return self.fault(io);
        }
        for (register, value) in [(LOW2, low), (HIGH2, high)] {
            io.write(register, value);
            if io.read(register) != value {
                return self.fault(io);
            }
        }
        let pad = R::Alt(Port::A);
        let isolated = io.read(pad);
        io.write_output(CTRL2, 15);
        if io.read(CTRL2) & 63 != 15 {
            io.write_output(CTRL2, STOP_MASKED);
            return self.fault(io);
        }
        io.write(pad, (isolated & !MUX) | ALT2);
        if io.read(pad) & MUX != ALT2 {
            // Restore the verified GPIO route once, even if the timer is stuck.
            io.write_output(CTRL2, STOP_MASKED);
            io.write(pad, isolated);
            return self.fault(io);
        }
        self.state = Pwm2State::Running {
            period_ticks: ticks,
        };
        Ok(())
    }

    fn fault(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.record_fault(self.readback(io))
    }

    fn record_fault(&mut self, status: Pwm2Readback) -> Result<(), Error> {
        self.state = Pwm2State::Fault {
            timer_stopped: status.control.is_some_and(|v| v & 1 == 0),
            pin_isolated: status.pa2_low == Some(true),
        };
        Err(Error::Readback)
    }
}

fn isolate(io: &mut impl Registers) -> bool {
    super::gpio_output(io, Port::A, 2, false).is_ok() && io.read(R::Data(Port::A)) & 4 == 0
}
