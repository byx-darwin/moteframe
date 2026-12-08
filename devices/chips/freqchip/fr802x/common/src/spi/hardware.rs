use core::fmt;

use moteframe_core::SpiWrite;

use super::{Config, Engine, Error, Register, Registers};

/// SPI blocks in the FR802x reference map. Verify the exact model before use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Instance {
    /// SPI0 in master mode.
    Spi0 = 0x5004_0000,
    /// SPI1 in master mode.
    Spi1 = 0x5014_0000,
}

struct Mmio(Instance);

impl Registers for Mmio {
    fn read(&mut self, register: Register) -> u32 {
        let pointer = (self.0 as usize + register as usize) as *const u32;
        // SAFETY: The owner established the mapped, clocked peripheral at claim.
        unsafe { pointer.read_volatile() }
    }

    fn write(&mut self, register: Register, value: u32) {
        let pointer = (self.0 as usize + register as usize) as *mut u32;
        // SAFETY: The owner established exclusive access to this peripheral.
        unsafe { pointer.write_volatile(value) };
    }
}

/// Owned, polled 8-bit SPI transmitter. Construct it in the owning task or loop.
pub struct Master<C>(Engine<Mmio, C>);

impl<C> fmt::Debug for Master<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Master").finish_non_exhaustive()
    }
}

impl<C: FnMut() -> u32> Master<C> {
    /// Configure a reset, exclusively owned SPI block in Motorola master mode.
    ///
    /// # Safety
    /// Verify the register map and clocks for this silicon. Reset the block and
    /// enable its clock before calling. Set SCK/MOSI mux before the first write.
    /// The board owns GPIO chip select and keeps hardware CS unmuxed. Exclude
    /// competing tasks, interrupts, DMA and display users of the controller.
    /// Keep the controller clock running and supply a nonblocking wrapping
    /// microsecond counter. The counter and clock source must be independent
    /// of this SPI block and remain valid for the lifetime of the owner.
    ///
    /// # Errors
    /// Rejects a controller that is not idle or fails register readback.
    pub unsafe fn claim(instance: Instance, now_us: C, config: Config) -> Result<Self, Error> {
        Engine::start(Mmio(instance), now_us, config).map(Self)
    }

    /// Discard the driver and reclaim its instance and counter without I/O.
    /// After any fault, reset the block and reinitialize the panel before reuse.
    #[must_use]
    pub fn into_parts(self) -> (Instance, C) {
        (self.0.io.0, self.0.clock)
    }
}

impl<C: FnMut() -> u32> SpiWrite for Master<C> {
    type Error = Error;

    fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.0.write(bytes)
    }
}
