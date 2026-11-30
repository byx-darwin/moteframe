use super::{Bus, Engine, Line, RESET, Register};
use core::ptr::{read_volatile, write_volatile};
use moteframe_i2c::{
    NormalAddress7,
    controller::{Controller, ControllerError},
};

const I2C0_BASE: usize = 0x5003_0000;
const INTERRUPT_ENABLE: usize = I2C0_BASE + 0x14;
const CONTROL1: usize = I2C0_BASE + 0x2c;
const EPB_GATES: usize = 0xe005_3014;
const APB0_GATES: usize = 0xe005_3024;
const FREE_COUNTER_US: usize = 0xe00c_0004;
const GPIO_A: usize = 0x5001_0000;
const GPIO_OUTPUT_DISABLE: usize = GPIO_A;
const GPIO_INPUT: usize = GPIO_A + 0x04;
const GPIO_CLEAR: usize = GPIO_A + 0x14;
const GPIO_INT_ENABLE: usize = GPIO_A + 0x1c;
const PORT_A: usize = 0xe005_2000;
const PULL_ENABLE: usize = PORT_A + 0x08;
const MUX: usize = PORT_A + 0x1c;
const PAD_INPUT: usize = PORT_A + 0x28;
const PAD_OPEN_DRAIN: usize = PORT_A + 0x2c;
const PINS: u32 = Line::Scl as u32 | Line::Sda as u32;
const AF2: u32 = 0x22;

// The controller uses the fixed 24 MHz peripheral clock. HCNT=115 and
// T_SP=1 give 120 clocks per half-cycle. Setup and hold follow SDK v0.3.6.
const MASTER_100_KHZ: u32 = (26 << 24) | (1 << 21) | (26 << 16) | (115 << 4) | (1 << 2);

/// Supported I²C0 pin routes on FR8029D.
#[derive(Clone, Copy, Debug)]
pub enum I2c0Pins {
    /// SCL on PA0, SDA on PA1, alternate function 2.
    Pa0Pa1,
}

/// FR8029D I²C0 master at a nominal 100 kHz, using external pull-ups.
///
/// Transfers use polling with interrupts enabled outside short GPIO and
/// clock-register updates. The owner supplies the critical-section backend
/// and serializes access. Use one controller on the bus. After a timeout,
/// incomplete read, or arbitration loss, call [`Controller::recover`].
pub struct I2c0(Engine<Mmio>);

impl I2c0 {
    /// Initializes I²C0 and claims its pin route.
    ///
    /// # Safety
    /// The caller owns I²C0, both pads, and their pin mux for all uses of
    /// the returned controller. The pins must be wired for open drain with
    /// external pull-ups at a supported voltage. Disable any shared function
    /// such as USB OTG. The 24 MHz clock and microsecond counter must remain
    /// available while operations run. Shared register writers must use the
    /// same critical section or be serialized by the application.
    pub unsafe fn new(pins: I2c0Pins) -> Self {
        let I2c0Pins::Pa0Pa1 = pins;
        critical_section::with(|_| {
            update(APB0_GATES, 0, (1 << 4) | (1 << 1));
            update(EPB_GATES, 0, 1 << 10);
        });
        let mut bus = Mmio;
        bus.select_gpio();
        bus.write(Register::Command, RESET);
        bus.select_controller();
        Self(Engine::new(bus))
    }
}

impl Controller for I2c0 {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        self.0.write(address, data)
    }

    fn read(&mut self, address: NormalAddress7, data: &mut [u8]) -> Result<(), ControllerError> {
        self.0.read(address, data)
    }

    fn write_read(
        &mut self,
        address: NormalAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError> {
        self.0.write_read(address, write, read)
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        self.0.recover()
    }
}

struct Mmio;

impl Bus for Mmio {
    fn read(&mut self, register: Register) -> u32 {
        read32(I2C0_BASE + register as usize)
    }

    fn write(&mut self, register: Register, value: u32) {
        write32(I2C0_BASE + register as usize, value);
    }

    fn now_us(&mut self) -> u32 {
        // The hardware counts down. Reflect it to use wrapping elapsed time.
        !read32(FREE_COUNTER_US)
    }

    fn select_gpio(&mut self) {
        write32(CONTROL1, MASTER_100_KHZ);
        critical_section::with(|_| {
            // Release both pins and preset the output latch low before muxing.
            update(GPIO_OUTPUT_DISABLE, 0, PINS);
            write32(GPIO_CLEAR, PINS);
            update(GPIO_INT_ENABLE, PINS, 0);
            update(PULL_ENABLE, PINS, 0);
            update(PAD_INPUT, 0, PINS);
            update(PAD_OPEN_DRAIN, PINS, 0);
            update(MUX, 0xff, 0);
        });
    }

    fn select_controller(&mut self) {
        write32(INTERRUPT_ENABLE, 0);
        write32(CONTROL1, MASTER_100_KHZ | 1);
        critical_section::with(|_| update(MUX, 0xff, AF2));
    }

    fn high(&mut self, line: Line) -> bool {
        read32(GPIO_INPUT) & line as u32 != 0
    }

    fn pull_low(&mut self, line: Line, low: bool) {
        let pin = line as u32;
        critical_section::with(|_| {
            if low {
                update(GPIO_OUTPUT_DISABLE, pin, 0);
            } else {
                update(GPIO_OUTPUT_DISABLE, 0, pin);
            }
        });
    }
}

fn read32(address: usize) -> u32 {
    // SAFETY: All callers use aligned, mapped FR8029D peripheral registers.
    unsafe { read_volatile(address as *const u32) }
}

fn write32(address: usize, value: u32) {
    // SAFETY: All callers use aligned, mapped FR8029D peripheral registers.
    unsafe { write_volatile(address as *mut u32, value) };
}

fn update(address: usize, clear: u32, set: u32) {
    write32(address, (read32(address) & !clear) | set);
}
