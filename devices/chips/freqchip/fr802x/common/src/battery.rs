//! One bounded FR802x VBAT/4 measurement using the board's IOLDO reference.

use core::num::NonZeroU16;

/// Convert an unsigned 12-bit VBAT/4 code to nominal millivolts, using
/// the board's measured IOLDO in millivolts. Saturated codes do not bound VBAT.
#[must_use]
pub fn millivolts(code: u16, ioldo_mv: NonZeroU16) -> Option<u32> {
    (code < 4096).then(|| (u32::from(code) * u32::from(ioldo_mv.get()) + 512) / 1024)
}

/// Reason a single sample was unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Another SARADC conversion or DMA transfer is active.
    Busy,
    /// The PMU transfer, analog reset or sample did not complete.
    Timeout,
    /// The power configuration could not be restored and verified. Reinitialize
    /// the analog domain before another user takes over.
    Restore,
}

#[cfg(any(test, target_arch = "arm"))]
mod conversion;
#[cfg(target_arch = "arm")]
pub use conversion::{read_pc1, read_raw};

/// One external-input failure and the independent restoration state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdcError {
    /// First failed step, including a failed restoration if the sample completed.
    pub first: Error,
    /// Analog power/PMU state requires explicit board recovery before another use.
    pub restore_uncertain: bool,
}
