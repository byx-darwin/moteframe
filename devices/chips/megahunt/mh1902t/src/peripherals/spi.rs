//! Dedicated SPIM0 device, mode 0, 8-bit, PB3 active-low GPIO select.
use super::{Clocks, Error, Port, Register as R, Registers, gpio_output, gpio_write, reg, update};
pub use embedded_hal::spi::SpiDevice;
use embedded_hal::spi::{self, Operation};
const GATE: u32 = 1 << 8;
const SYSTEM: R = reg(0x4001_f018);
const MODE: R = reg(0x4001_a000);
const ENABLE: R = reg(0x4001_a008);
const SELECT: R = reg(0x4001_a010);
const DIV: R = reg(0x4001_a014);
const STATUS: R = reg(0x4001_a028);
const MASK: R = reg(0x4001_a02c);
const RAW: R = reg(0x4001_a034);
const DATA: R = reg(0x4001_a060);

impl spi::Error for Error {
    fn kind(&self) -> spi::ErrorKind {
        spi::ErrorKind::Other
    }
}

/// Exclusive SPIM0 with a caller-supplied nanosecond delay.
pub struct Spi<'a, T, D> {
    io: &'a mut T,
    budget: u32,
    delay: D,
    poisoned: bool,
    release_failed: bool,
}
impl<T, D> core::fmt::Debug for Spi<'_, T, D> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Spi")
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}
impl<'a, T: Registers, D: FnMut(u32)> Spi<'a, T, D> {
    /// Reserve PB2..PB5 before calling. Uses an even divisor, never above `max_hz`.
    /// # Errors
    /// Reject impossible rates and zero poll budgets before touching GPIO.
    /// Drop and explicitly reinitialize after any failed transaction.
    pub fn new(
        io: &'a mut T,
        c: Clocks,
        max_hz: u32,
        budget: u32,
        delay: D,
    ) -> Result<Self, Error> {
        if max_hz == 0 || budget == 0 {
            return Err(Error::InvalidConfig);
        }
        let div = (c.bus_ms * 1000).div_ceil(max_hz).next_multiple_of(2);
        if div > 65534 {
            return Err(Error::InvalidConfig);
        }
        let gates = GATE | (1 << 20);
        update(io, R::Gate, gates, gates)?;
        gpio_output(io, Port::B, 3, true)?;
        if io.read(R::Data(Port::B)) & 0x80008 != 0x80008 {
            return Err(Error::Readback);
        }
        io.write(R::Reset, GATE);
        update(io, SYSTEM, 1 << 24, 0)?;
        io.write_output(ENABLE, 0);
        if io.read(ENABLE) != 0 {
            return Err(Error::Readback);
        }
        for (r, v) in [(MASK, 0), (MODE, 7), (DIV, div), (SELECT, 1)] {
            io.write(r, v);
            if io.read(r) != v {
                return Err(Error::Readback);
            }
        }
        io.write_output(ENABLE, 1);
        if io.read(ENABLE) != 1 {
            return Err(Error::Readback);
        }
        update(io, R::Alt(Port::B), 0xf30, 0)?;
        Ok(Self {
            io,
            budget,
            delay,
            poisoned: false,
            release_failed: false,
        })
    }
    /// The chip select release failed, possibly alongside a transfer error.
    #[must_use]
    pub fn release_failed(&self) -> bool {
        self.release_failed
    }
    fn select(&mut self, active: bool) -> Result<(), Error> {
        gpio_write(self.io, Port::B, 3, !active)?;
        if self.io.read(R::Data(Port::B)) & 0x80008 != if active { 0 } else { 0x80008 } {
            return Err(Error::Readback);
        }
        Ok(())
    }
    fn wait(&mut self, mask: u32, value: u32) -> Result<(), Error> {
        for _ in 0..self.budget {
            let status = self.io.read(STATUS);
            if self.io.read(RAW) & 0x2e != 0 || status & 0x60 != 0 {
                return Err(Error::Transfer);
            }
            if status & mask == value {
                return Ok(());
            }
        }
        Err(Error::Timeout)
    }
    fn byte(&mut self, v: u8) -> Result<u8, Error> {
        self.wait(2, 2)?;
        self.io.write(DATA, u32::from(v));
        self.wait(8, 8)?;
        Ok(self.io.read(DATA).to_le_bytes()[0])
    }
    fn execute(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Error> {
        for op in ops {
            match op {
                Operation::Read(buf) => {
                    for b in &mut **buf {
                        *b = self.byte(0)?;
                    }
                }
                Operation::Write(buf) => {
                    for &b in *buf {
                        self.byte(b)?;
                    }
                }
                Operation::Transfer(rx, tx) => {
                    for i in 0..rx.len().max(tx.len()) {
                        let next = self.byte(tx.get(i).copied().unwrap_or(0))?;
                        if let Some(b) = rx.get_mut(i) {
                            *b = next;
                        }
                    }
                }
                Operation::TransferInPlace(buf) => {
                    for b in &mut **buf {
                        *b = self.byte(*b)?;
                    }
                }
                Operation::DelayNs(ns) => {
                    self.wait(0xd, 4)?;
                    (self.delay)(*ns);
                }
            }
        }
        self.wait(0xd, 4)
    }
}
impl<T, D> spi::ErrorType for Spi<'_, T, D> {
    type Error = Error;
}
impl<T: Registers, D: FnMut(u32)> SpiDevice for Spi<'_, T, D> {
    fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::RecoveryRequired);
        }
        if ops.is_empty() {
            return Ok(());
        }
        self.poisoned = true;
        let result = self.select(true).and_then(|()| self.execute(ops));
        if result.is_err() {
            self.io.write_output(ENABLE, 0);
        }
        let release = self.select(false);
        self.release_failed = release.is_err();
        result?;
        release?;
        self.poisoned = false;
        Ok(())
    }
}

/// Quiesce the exclusively owned reference SPIM0 and PB3 after a terminal fault.
/// A failed transaction has already issued disable. Never retry that write.
/// # Errors
/// Unconfirmed gate, shifter, GPIO mode, latch or pad. Do not reuse the route.
pub fn shutdown(io: &mut impl Registers, attempted: bool) -> Result<(), Error> {
    let gates = GATE | (1 << 20);
    if io.read(R::Gate) & gates != gates {
        return Err(Error::Readback);
    }
    if !attempted && io.read(ENABLE) != 0 {
        io.write(ENABLE, 0);
    }
    if io.read(ENABLE) != 0
        || io.read(STATUS) & 1 != 0
        || io.read(R::Alt(Port::B)) & 0xc0 != 0x40
        || io.read(R::Direction(Port::B)) & 8 != 0
        || io.read(R::Data(Port::B)) & 0x80008 != 0x80008
    {
        return Err(Error::Readback);
    }
    Ok(())
}
