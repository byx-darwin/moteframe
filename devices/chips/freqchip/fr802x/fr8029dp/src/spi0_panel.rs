//! SPI0 panel route setup using the `FR802x` reference manual, sections 3.4 and 8.
#![allow(unsafe_code)]

use core::num::NonZeroU32;

use super::{Spi0WriteRoute, output_pads};
use crate::spi::{Config, Error, Instance, Master, Mode};

const CLOCK_24_MHZ: NonZeroU32 = match NonZeroU32::new(24_000_000) {
    Some(clock) => clock,
    None => unreachable!(),
};
const SOC_GATE: usize = 0xe005_300c;
const APB0: u32 = 1 << 6;
const APB0_SELECT: usize = 0xe005_3018;
const SPI_SOURCE: u32 = 3 << 6;
const APB0_DIVIDE: usize = 0xe005_301c;
const SPI_DIVIDER: u32 = 15 << 12;
const APB0_GATE: usize = 0xe005_3024;
const SPI0: u32 = 1 << 5;
const RESET2: usize = 0xe005_4008;
const RESET_POLLS: usize = 64;
/// SPI0 panel route could not be activated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spi0SetupError {
    /// A clock source, divider or gate did not accept its setting.
    Clock,
    /// The SPI0 reset bit remained set beyond the poll limit.
    Reset,
    /// The transmit configuration or controller readback failed.
    Controller(Error),
    /// At least one selected pad did not accept its output configuration.
    Pad,
}

impl Spi0WriteRoute {
    /// Enable and reset SPI0 with a 24 MHz source, configure the transmitter,
    /// then route SCK and MOSI to the selected pads.
    ///
    /// # Safety
    /// The board must exclusively own SPI0, the selected pads and SPI0's clock
    /// fields, with no competing peripheral, interrupt or DMA access. Provide
    /// a running 24 MHz source and an independent, nonblocking microsecond
    /// counter. Keep GPIO chip select inactive during setup and leave hardware
    /// CS unmuxed. Install a `critical-section` backend and have other users
    /// synchronize access to these shared registers with it.
    ///
    /// # Errors
    /// Returns the first invalid timing, clock, reset, transmitter or pad error.
    /// Failures before pin setup leave both pads untouched. A failed readback
    /// during pin setup attempts to restore the selected fields. On a setup
    /// failure, the driver gates SPI0 before attempting to restore its previous
    /// source and divider. Keep chip select inactive until a retry succeeds.
    pub unsafe fn claim<C: FnMut() -> u32>(
        self,
        now_us: C,
        mode: Mode,
        limit_hz: NonZeroU32,
        timeout_us: NonZeroU32,
    ) -> Result<Master<C>, Spi0SetupError> {
        let config = Config::new(mode, CLOCK_24_MHZ, limit_hz, timeout_us)
            .map_err(Spi0SetupError::Controller)?;
        let clock = critical_section::with(|_| enable_clock())?;
        let setup = (|| {
            // A previous timed-out pulse can still be pending. Let it settle
            // before issuing a new write-one pulse to just the SPI0 bit.
            if !reset_idle() {
                return Err(Spi0SetupError::Reset);
            }
            write(RESET2, SPI0);
            if !reset_idle() {
                return Err(Spi0SetupError::Reset);
            }
            // SAFETY: SPI0 is reset and clocked, and the caller owns it.
            let master = unsafe { Master::claim(Instance::Spi0, now_us, config) }
                .map_err(Spi0SetupError::Controller)?;
            if !critical_section::with(|_| output_pads::configure([self.sck, self.mosi], 3)) {
                return Err(Spi0SetupError::Pad);
            }
            Ok(master)
        })();
        if setup.is_err() {
            critical_section::with(|_| clock.restore_disabled());
        }
        setup
    }
}

fn reset_idle() -> bool {
    (0..RESET_POLLS).any(|_| read(RESET2) & SPI0 == 0)
}

struct ClockSettings {
    source: u32,
    divider: u32,
}

impl ClockSettings {
    fn restore_disabled(&self) {
        if disable_spi_clock() {
            update(APB0_SELECT, SPI_SOURCE, self.source);
            update(APB0_DIVIDE, SPI_DIVIDER, self.divider);
        }
    }
}

fn disable_spi_clock() -> bool {
    update(APB0_GATE, SPI0, 0);
    read(APB0_GATE) & SPI0 == 0
}

fn enable_clock() -> Result<ClockSettings, Spi0SetupError> {
    // APB0 is a shared parent. Enable it, and leave its ownership with the board.
    update(SOC_GATE, 0, APB0);
    if read(SOC_GATE) & APB0 == 0 || !disable_spi_clock() {
        return Err(Spi0SetupError::Clock);
    }
    let prior = ClockSettings {
        source: read(APB0_SELECT) & SPI_SOURCE,
        divider: read(APB0_DIVIDE) & SPI_DIVIDER,
    };
    update(APB0_SELECT, SPI_SOURCE, 0);
    update(APB0_DIVIDE, SPI_DIVIDER, 0);
    if read(APB0_SELECT) & SPI_SOURCE != 0 || read(APB0_DIVIDE) & SPI_DIVIDER != 0 {
        prior.restore_disabled();
        return Err(Spi0SetupError::Clock);
    }
    update(APB0_GATE, 0, SPI0);
    if read(APB0_GATE) & SPI0 == 0 {
        prior.restore_disabled();
        return Err(Spi0SetupError::Clock);
    }
    Ok(prior)
}

fn read(address: usize) -> u32 {
    // SAFETY: The setup only reads aligned FR8029DP clock, reset and pad registers.
    unsafe { (address as *const u32).read_volatile() }
}

fn write(address: usize, value: u32) {
    // SAFETY: The setup only writes aligned FR8029DP clock, reset and pad registers.
    unsafe { (address as *mut u32).write_volatile(value) };
}

fn update(address: usize, clear: u32, set: u32) {
    write(address, (read(address) & !clear) | set);
}
