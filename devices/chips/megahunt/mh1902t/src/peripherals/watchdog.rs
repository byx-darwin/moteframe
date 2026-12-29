//! Reset-mode watchdog. A running watchdog cannot be taken over implicitly.
use super::{Clocks, Error, Register as R, Registers, reg};
const CONTROL: R = reg(0x4001_c000);
const FEED: R = reg(0x4001_c00c);
const RELOAD: R = reg(0x4001_c01c);

/// Proof of successful setup for this boot. Dropping it does not stop the timer.
#[derive(Debug)]
pub struct Watchdog(u32);

/// Start once under exclusive ownership with a PCLK-derived reload.
/// # Errors
/// Reject invalid intervals, already enabled WDT and readback failure.
/// Failure after enable must be treated as potentially armed.
pub fn start(io: &mut impl Registers, c: Clocks, ms: u32) -> Result<Watchdog, Error> {
    start_tracked(io, c, ms, || {})
}

/// As [`start`], publishing potential watchdog ownership before enable.
/// Also signal an already running device without touching its configuration.
/// The callback must not access the watchdog or feed it.
/// # Errors
/// A failure after the callback must be treated as potentially armed.
pub fn start_tracked(
    io: &mut impl Registers,
    c: Clocks,
    ms: u32,
    mark_armed: impl FnOnce(),
) -> Result<Watchdog, Error> {
    let ticks = c
        .bus_ms
        .checked_mul(ms)
        .filter(|&v| v != 0)
        .ok_or(Error::InvalidConfig)?;
    let mode = io.read(CONTROL);
    if mode & 1 != 0 {
        mark_armed();
        return Err(Error::RecoveryRequired);
    }
    io.write(RELOAD, ticks);
    if io.read(RELOAD) != ticks {
        return Err(Error::Readback);
    }
    mark_armed();
    io.write(CONTROL, (mode & !2) | 1);
    let dog = Watchdog(ticks);
    dog.feed(io)?;
    Ok(dog)
}
impl Watchdog {
    /// Issue one reload only after a healthy application cycle.
    /// # Errors
    /// Refuse to feed a changed or disabled watchdog.
    pub fn feed(&self, io: &mut impl Registers) -> Result<(), Error> {
        if io.read(CONTROL) & 3 != 1 || io.read(RELOAD) != self.0 {
            return Err(Error::Readback);
        }
        io.write(FEED, 0x76);
        Ok(())
    }
}
