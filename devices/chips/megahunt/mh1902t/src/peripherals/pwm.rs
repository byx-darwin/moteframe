//! TIMM0 channel 4 on PA4. Channel 0 remains owned by the heartbeat.
use super::{Clocks, Error, Port, Register as R, Registers, reg, update};
const CONTROL: R = reg(0x4001_3058);
const LOW: R = reg(0x4001_3050);
const HIGH: R = reg(0x4001_30c0);

/// Start active-high PWM on an exclusively reserved PA4 and timer 4.
/// Duty is in thousandths, with both phases at least one PCLK cycle.
/// # Errors
/// Invalid parameters cause no writes. Reject failed configuration readback.
pub fn start(io: &mut impl Registers, c: Clocks, hz: u32, duty: u16) -> Result<(), Error> {
    let total = (c.bus_ms * 1000)
        .checked_div(hz)
        .ok_or(Error::InvalidConfig)?;
    if !(1..1000).contains(&duty) {
        return Err(Error::InvalidConfig);
    }
    let high = u32::try_from(u64::from(total) * u64::from(duty) / 1000)
        .map_err(|_| Error::InvalidConfig)?;
    if high == 0 || high >= total {
        return Err(Error::InvalidConfig);
    }
    let mask = (1 << 21) | (1 << 20);
    update(io, R::Gate, mask, mask)?;
    stop(io)?;
    // TIMM0 counts down through zero, including the final tick in each phase.
    let low_load = total - high - 1;
    let high_load = high - 1;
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
