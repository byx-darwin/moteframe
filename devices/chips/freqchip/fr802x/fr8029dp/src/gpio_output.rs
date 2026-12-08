//! Checked GPIO output for the FR8029DP QFN68 board routes.
#![allow(unsafe_code)]

use moteframe_core::OutputPin;

use super::{OutputGpioRoute, Pad, output_pads};

const SOC_GATE: usize = 0xe005_300c;
const BANK_GATE: usize = 0xe005_3024;
const BANK_GPIO: usize = 0x5001_0000;
const LATCH: usize = 0x08;
const SET: usize = 0x10;
const CLEAR: usize = 0x14;
const LOCK: usize = 0x18;
const IRQ_ENABLE: usize = 0x1c;

/// Failure detected while claiming or updating a GPIO output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GpioOutputError {
    /// The GPIO clock is gated or its enable setting did not take effect.
    Clock,
    /// The selected output is locked.
    Locked,
    /// The driver could not be released for safe preload.
    StillDriving,
    /// The GPIO interrupt could not be masked during setup.
    Interrupt,
    /// The pad did not enter or retain push-pull GPIO mode.
    Pad,
    /// The GPIO output driver is disabled.
    Released,
    /// The output latch did not accept the requested level.
    Latch,
}

/// Exclusively owned GPIO output whose writes verify the controller latch.
///
/// Latch readback reports the controller state. Confirm the pin voltage and
/// the panel's inactive level on the product board.
#[derive(Debug)]
pub struct GpioOutput(Pad);

impl OutputGpioRoute {
    /// Preload the safe idle level before enabling the GPIO output.
    ///
    /// # Safety
    /// Own the physical pad and GPIO output for its lifetime, release prior
    /// peripheral/PMU aliases and provide any external pull required while it
    /// is high impedance. Install a critical-section implementation and
    /// synchronize shared clock, pad and GPIO register modifications with it.
    /// Do not gate this GPIO bank while the output is in use. Both logical
    /// levels must be electrically safe for other attached circuitry.
    ///
    /// # Errors
    /// Returns the first failed readback. A failure before output enable
    /// may leave the pad released and its shared bank clocks enabled.
    pub unsafe fn claim(self, idle_high: bool) -> Result<GpioOutput, GpioOutputError> {
        critical_section::with(|_| Registers::for_pad(self.0).enable(self.0, idle_high))?;
        Ok(GpioOutput(self.0))
    }
}

impl OutputPin for GpioOutput {
    type Error = GpioOutputError;

    fn set_level(&mut self, high: bool) -> Result<(), Self::Error> {
        let registers = Registers::for_pad(self.0);
        registers.check_clock()?;
        registers.check_lock()?;
        if !output_pads::gpio_push_pull(self.0) {
            return Err(GpioOutputError::Pad);
        }
        registers.check_enabled()?;
        registers.latch(high)
    }
}

struct Registers {
    bank: usize,
    bit: u32,
}

impl Registers {
    fn for_pad(pad: Pad) -> Self {
        let (bank, pin) = match pad {
            Pad::A(pin) => (0, pin),
            Pad::B(pin) => (1, pin),
            Pad::C(pin) => (2, pin),
        };
        Self {
            bank,
            bit: 1 << pin,
        }
    }

    fn gpio(&self) -> usize {
        BANK_GPIO + self.bank * 0x10_0000
    }

    fn apb(&self) -> u32 {
        1 << (6 + self.bank)
    }

    fn gate(&self) -> usize {
        BANK_GATE + self.bank * 12
    }

    fn gate_bit(&self) -> u32 {
        if self.bank == 0 { 2 } else { 4 }
    }

    fn check_clock(&self) -> Result<(), GpioOutputError> {
        if read(SOC_GATE) & self.apb() == 0 || read(self.gate()) & self.gate_bit() == 0 {
            return Err(GpioOutputError::Clock);
        }
        Ok(())
    }

    fn check_lock(&self) -> Result<(), GpioOutputError> {
        if read(self.gpio() + LOCK) & self.bit != 0 {
            return Err(GpioOutputError::Locked);
        }
        Ok(())
    }

    fn check_enabled(&self) -> Result<(), GpioOutputError> {
        if read(self.gpio()) & self.bit != 0 {
            return Err(GpioOutputError::Released);
        }
        Ok(())
    }

    fn enable(&self, pad: Pad, high: bool) -> Result<(), GpioOutputError> {
        update(SOC_GATE, 0, self.apb());
        if read(SOC_GATE) & self.apb() == 0 {
            return Err(GpioOutputError::Clock);
        }
        update(self.gate(), 0, self.gate_bit());
        self.check_clock()?;
        self.check_lock()?;

        let gpio = self.gpio();
        update(gpio, 0, self.bit); // Output enable is active low.
        if read(gpio) & self.bit == 0 {
            return Err(GpioOutputError::StillDriving);
        }
        update(gpio + IRQ_ENABLE, self.bit, 0);
        if read(gpio + IRQ_ENABLE) & self.bit != 0 {
            return Err(GpioOutputError::Interrupt);
        }
        self.latch(high)?;
        if !output_pads::configure([pad], 0) {
            return Err(GpioOutputError::Pad);
        }
        update(gpio, self.bit, 0);
        self.check_enabled()
    }

    fn latch(&self, high: bool) -> Result<(), GpioOutputError> {
        let gpio = self.gpio();
        write(gpio + if high { SET } else { CLEAR }, self.bit);
        if (read(gpio + LATCH) & self.bit != 0) != high {
            return Err(GpioOutputError::Latch);
        }
        Ok(())
    }
}

fn read(address: usize) -> u32 {
    // SAFETY: Addresses are aligned FR8029DP clock, pad or GPIO registers.
    unsafe { (address as *const u32).read_volatile() }
}

fn write(address: usize, value: u32) {
    // SAFETY: Addresses are aligned FR8029DP clock or GPIO registers.
    unsafe { (address as *mut u32).write_volatile(value) };
}

fn update(address: usize, clear: u32, set: u32) {
    write(address, (read(address) & !clear) | set);
}
