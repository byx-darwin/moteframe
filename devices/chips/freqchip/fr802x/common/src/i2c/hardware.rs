use moteframe_i2c::controller::ControllerError;

use super::engine::{Bus, Engine, Line, Register};

const EPB_GATES: usize = 0xe005_3014;
const SOC_GATES: usize = 0xe005_300c;
const FREE_COUNTER_US: usize = 0xe00c_0004;

const IRQ_ENABLE: usize = 0x14;
const CONTROL1: usize = 0x2c;
const GPIO_OUTPUT_DISABLE: usize = 0x00;
const GPIO_INPUT: usize = 0x04;
const GPIO_CLEAR: usize = 0x14;
const GPIO_OUTPUT_LOCK: usize = 0x18;
const GPIO_LOCK_WRITE_KEY: u32 = 1 << 16;
const GPIO_INT_ENABLE: usize = 0x1c;
const PULL_ENABLE: usize = 0x08;
const MUX_LOW: usize = 0x1c;
const PAD_INPUT: usize = 0x28;
const PAD_OPEN_DRAIN: usize = 0x2c;

// 24 MHz peripheral clock, 120 cycles per half period. See SDK v0.3.6 driver_i2c.c.
const MASTER_100_KHZ: u32 = (26 << 24) | (1 << 21) | (26 << 16) | (115 << 4) | (1 << 2);

/// Pin routes accepted by the FR8029D I²C0 constructor.
#[derive(Clone, Copy, Debug)]
pub enum I2c0Pins {
    /// PA0 SCL and PA1 SDA, alternate function 2.
    Pa0Pa1,
}

pub struct Pb0Pb1;
pub struct Pb2Pb3;

struct Apb {
    gates: usize,
    soc_enable: u32,
}

const APB0: Apb = Apb {
    gates: 0xe005_3024,
    soc_enable: 1 << 6,
};
const APB1: Apb = Apb {
    gates: 0xe005_3030,
    soc_enable: 1 << 7,
};

struct Block {
    base: usize,
    apb: Apb,
    enable: u32,
}

struct Port {
    gpio: usize,
    pads: usize,
    apb: Apb,
    enable: u32,
}

// Freqchip SDK v0.3.6 fr802x.h and system_fr802x.h. The alternate bases
// in reference manual V1.5 §9.4.1 overlap the SDK UARTs.
const I2C0: Block = Block {
    base: 0x5003_0000,
    apb: APB0,
    enable: 1 << 4,
};
const I2C1: Block = Block {
    base: 0x5013_0000,
    apb: APB1,
    enable: 1 << 5,
};
const PORT_B: Port = Port {
    gpio: 0x5011_0000,
    pads: 0xe005_2030,
    apb: APB1,
    enable: 1 << 2,
};
const PORT_A: Port = Port {
    gpio: 0x5001_0000,
    pads: 0xe005_2000,
    apb: APB0,
    enable: 1 << 1,
};

trait Route {
    const BLOCK: Block;
    const PORT: Port;
    const SCL: u8;
}

impl Route for I2c0Pins {
    const BLOCK: Block = I2C0;
    const PORT: Port = PORT_A;
    const SCL: u8 = 0;
}

impl Route for Pb0Pb1 {
    const BLOCK: Block = I2C0;
    const PORT: Port = PORT_B;
    const SCL: u8 = 0;
}

impl Route for Pb2Pb3 {
    const BLOCK: Block = I2C1;
    const PORT: Port = PORT_B;
    const SCL: u8 = 2;
}

trait Registers {
    fn read(&mut self, address: usize) -> u32;
    fn write(&mut self, address: usize, value: u32);
    /// Atomic against other users of the shared clock, GPIO and mux registers.
    fn update(&mut self, address: usize, clear: u32, set: u32);
}

pub struct Mmio<I, P> {
    io: I,
    _route: P,
}

fn initialize<I: Registers, P: Route>(mut io: I, route: P) -> Engine<Mmio<I, P>> {
    // I²C0 on PB0/PB1 spans both APB bridges. Enable every required
    // parent before its peripheral or GPIO can be accessed after reset.
    io.update(
        SOC_GATES,
        0,
        P::BLOCK.apb.soc_enable | P::PORT.apb.soc_enable,
    );
    io.update(P::BLOCK.apb.gates, 0, P::BLOCK.enable);
    io.update(P::PORT.apb.gates, 0, P::PORT.enable);
    io.update(EPB_GATES, 0, 1 << 10);
    Engine::from_bus(Mmio { io, _route: route })
}

impl<I: Registers, P: Route> Bus for Mmio<I, P> {
    fn read(&mut self, register: Register) -> u32 {
        self.io.read(P::BLOCK.base + register as usize)
    }

    fn write(&mut self, register: Register, value: u32) {
        self.io.write(P::BLOCK.base + register as usize, value);
    }

    fn now_us(&mut self) -> u32 {
        !self.io.read(FREE_COUNTER_US)
    }

    fn select_gpio(&mut self) -> Result<(), ControllerError> {
        let pins = 3 << P::SCL;
        let port = P::PORT;
        let lock = port.gpio + GPIO_OUTPUT_LOCK;
        if self.io.read(lock) & pins != 0 {
            // OLCKR accepts pin changes only with LCKK set in the same write.
            self.io.update(lock, pins, GPIO_LOCK_WRITE_KEY);
            if self.io.read(lock) & pins != 0 {
                return Err(ControllerError::BusStuck);
            }
        }
        self.io.write(P::BLOCK.base + CONTROL1, MASTER_100_KHZ);
        // Release before changing mux. GPIO outputs have a low-only latch.
        self.io.update(port.gpio + GPIO_OUTPUT_DISABLE, 0, pins);
        self.io.write(port.gpio + GPIO_CLEAR, pins);
        self.io.update(port.gpio + GPIO_INT_ENABLE, pins, 0);
        self.io.update(port.pads + PULL_ENABLE, pins, 0);
        self.io.update(port.pads + PAD_INPUT, 0, pins);
        // The SDK selects AF_PP with pad ODEN off: I²C controls its own output
        // enables. GPIO recovery releases a line by disabling its low output.
        self.io.update(port.pads + PAD_OPEN_DRAIN, pins, 0);
        self.io.update(port.pads + MUX_LOW, 0xff << (P::SCL * 4), 0);
        Ok(())
    }

    fn select_controller(&mut self) {
        self.io.write(P::BLOCK.base + IRQ_ENABLE, 0);
        self.io.write(P::BLOCK.base + CONTROL1, MASTER_100_KHZ | 1);
        let shift = P::SCL * 4;
        self.io
            .update(P::PORT.pads + MUX_LOW, 0xff << shift, 0x22 << shift);
    }

    fn high(&mut self, line: Line) -> bool {
        self.io.read(P::PORT.gpio + GPIO_INPUT) & ((line as u32) << P::SCL) != 0
    }

    fn pull_low(&mut self, line: Line, low: bool) {
        let bit = (line as u32) << P::SCL;
        if low {
            self.io.update(P::PORT.gpio + GPIO_OUTPUT_DISABLE, bit, 0);
        } else {
            self.io.update(P::PORT.gpio + GPIO_OUTPUT_DISABLE, 0, bit);
        }
    }
}

#[cfg(target_arch = "arm")]
pub use device::{I2c0Pa0Pa1, I2c0Pb0Pb1, I2c1Pb2Pb3};

#[cfg(target_arch = "arm")]
mod device {
    use super::*;
    use core::ptr::{read_volatile, write_volatile};

    pub struct Volatile;

    impl Registers for Volatile {
        fn read(&mut self, address: usize) -> u32 {
            // SAFETY: The fixed routes use aligned, mapped FR802x registers.
            unsafe { read_volatile(address as *const u32) }
        }

        fn write(&mut self, address: usize, value: u32) {
            // SAFETY: The fixed routes use aligned, mapped FR802x registers.
            unsafe { write_volatile(address as *mut u32, value) };
        }

        fn update(&mut self, address: usize, clear: u32, set: u32) {
            critical_section::with(|_| {
                let value = (self.read(address) & !clear) | set;
                self.write(address, value);
            });
        }
    }

    /// I²C0 master on PA0 (SCL) and PA1 (SDA) at nominal 100 kHz.
    pub type I2c0Pa0Pa1 = Engine<Mmio<Volatile, I2c0Pins>>;
    /// I²C0 master on PB0 (SCL) and PB1 (SDA) at nominal 100 kHz.
    pub type I2c0Pb0Pb1 = Engine<Mmio<Volatile, Pb0Pb1>>;
    /// I²C1 master on PB2 (SCL) and PB3 (SDA) at nominal 100 kHz.
    pub type I2c1Pb2Pb3 = Engine<Mmio<Volatile, Pb2Pb3>>;

    impl I2c0Pa0Pa1 {
        /// Initializes I²C0 and claims its PA0/PA1 pin route.
        ///
        /// # Safety
        /// The caller exclusively owns I²C0 and both pads. See the
        /// [FR802x hardware requirements](crate::i2c).
        pub unsafe fn new(pins: I2c0Pins) -> Self {
            initialize(Volatile, pins)
        }
    }

    impl I2c0Pb0Pb1 {
        /// Initializes I²C0 and claims PB0/PB1.
        ///
        /// # Safety
        /// The caller exclusively owns I²C0 and both pads. See the
        /// [FR802x hardware requirements](crate::i2c).
        pub unsafe fn new() -> Self {
            initialize(Volatile, Pb0Pb1)
        }
    }

    impl I2c1Pb2Pb3 {
        /// Initializes I²C1 and claims PB2/PB3.
        ///
        /// # Safety
        /// The caller exclusively owns I²C1 and both pads. See the
        /// [FR802x hardware requirements](crate::i2c).
        pub unsafe fn new() -> Self {
            initialize(Volatile, Pb2Pb3)
        }
    }
}

#[cfg(test)]
#[path = "register_tests.rs"]
mod register_tests;
