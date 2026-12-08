//! FR802x synchronous SPI master for write-only peripherals using GPIO select.
use core::num::NonZeroU32;

#[cfg(any(test, target_arch = "arm"))]
mod engine;
#[cfg(any(test, target_arch = "arm"))]
use engine::{Engine, Register, Registers};
#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(target_arch = "arm")]
pub use hardware::{Instance, Master};

/// Clock polarity and phase in Motorola frame format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Mode {
    /// Idle low, sample the leading edge.
    Mode0 = 0,
    /// Idle low, sample the trailing edge.
    Mode1 = 1 << 7,
    /// Idle high, sample the leading edge.
    Mode2 = 1 << 6,
    /// Idle high, sample the trailing edge.
    Mode3 = (1 << 6) | (1 << 7),
}

/// Invalid configuration or a failed transfer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The SPI divider cannot meet the requested clock limit.
    Frequency,
    /// The transfer deadline exceeds half the wrapping timer period.
    Deadline,
    /// The bus was busy or contained bytes from an earlier owner.
    NotIdle,
    /// The controller failed configuration readback.
    Configuration,
    /// The controller reported a receive overflow or an unexpected RX byte.
    Receive,
    /// A complete write did not finish before the deadline or poll limit.
    Timeout,
    /// A failed transfer left panel command state uncertain. Reset before reusing it.
    RecoveryRequired,
}

/// Timing provided by the board for one 8-bit SPI master.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Config {
    #[cfg_attr(not(any(test, target_arch = "arm")), allow(dead_code))]
    mode: Mode,
    divider: u16,
    source_hz: NonZeroU32,
    #[cfg_attr(not(any(test, target_arch = "arm")), allow(dead_code))]
    timeout_us: NonZeroU32,
}

impl Config {
    /// Choose the highest serial clock at or below the peripheral's limit.
    /// Supply the actual SPI block clock after the board's clock mux and divider.
    /// `timeout_us` covers the entire operation, including the last shifted bit.
    ///
    /// # Errors
    /// Rejects a rate below the range of the divider or an ambiguous deadline.
    pub fn new(
        mode: Mode,
        source_hz: NonZeroU32,
        limit_hz: NonZeroU32,
        timeout_us: NonZeroU32,
    ) -> Result<Self, Error> {
        if timeout_us.get() > u32::MAX / 2 {
            return Err(Error::Deadline);
        }
        let scale = source_hz.get().div_ceil(limit_hz.get().saturating_mul(2));
        let divider = u16::try_from(scale - 1).map_err(|_| Error::Frequency)?;
        Ok(Self {
            mode,
            divider,
            source_hz,
            timeout_us,
        })
    }

    /// Serial clock in hertz, rounded up if it is fractional.
    #[must_use]
    pub fn serial_clock_hz(self) -> u32 {
        self.source_hz
            .get()
            .div_ceil(2 * (u32::from(self.divider) + 1))
    }
}

#[cfg(test)]
mod tests;
