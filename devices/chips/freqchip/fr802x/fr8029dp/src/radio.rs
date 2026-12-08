//! FR8029DP qualification path for the single-reference `FR802x` radio profile.
use core::fmt;
use fr802x_common::radio::trim::{RadioTrim, TrimError};

#[cfg(feature = "radio-initiator")]
pub use fr802x_common::radio::initiator::TrialRequest;
#[cfg(feature = "radio-scan")]
pub use fr802x_common::radio::scanner::{LegacyPdu, PassiveScanWindow};
pub use fr802x_common::radio::trim::TRIM_BYTES;

#[cfg(target_arch = "arm")]
#[allow(unsafe_code)]
mod hardware;
#[cfg(all(target_arch = "arm", feature = "radio-initiator"))]
pub use fr802x_common::radio::hardware::central_probe;
#[cfg(all(target_arch = "arm", feature = "radio-scan"))]
pub use fr802x_common::radio::hardware::passive_probe::{
    ScanError, ScanEvent, advertises_uuid128, run_passive_probe,
};
#[cfg(all(target_arch = "arm", feature = "radio-peripheral"))]
pub use fr802x_common::radio::hardware::peripheral;
#[cfg(target_arch = "arm")]
pub use hardware::{initialize, reset_scheduler};

/// Failure reported before the first BLE scan event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    /// The factory record checksum is incorrect.
    TrimChecksum = 12,
    /// FT layout or calibration values do not fit the supported modem profile.
    TrimUnsupported = 13,
    /// MCU or peripheral clocks are outside the undivided 24 MHz profile.
    Clock = 14,
    /// The baseband did not reset before the poll limit.
    BasebandReset = 16,
    /// The modem reports the alternate PA.
    PowerAmplifier = 17,
    /// A qualified board timing word is required.
    BoardTiming = 18,
    /// Baseband revision `0x1949_1001` did not respond.
    BasebandIdentity = 19,
}

/// Qualified timing and validated factory calibration from the same physical unit.
pub struct RadioProfile {
    timing: u32,
    #[cfg_attr(
        not(target_arch = "arm"),
        allow(
            dead_code,
            reason = "Host validates provisioning; ARM consumes the trim"
        )
    )]
    trim: RadioTrim,
}

impl fmt::Debug for RadioProfile {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("RadioProfile").finish_non_exhaustive()
    }
}

impl RadioProfile {
    /// Validate the unit's own factory calibration and board-supplied event timing.
    ///
    /// # Errors
    /// Rejects absent or erased timing, corrupt FT, unsupported calibration, or
    /// a derived scale that will not fit the modem's 12-bit fields.
    pub fn from_unit(event_timing: u32, bytes: &[u8; TRIM_BYTES]) -> Result<Self, Error> {
        if matches!(event_timing, 0 | u32::MAX) {
            return Err(Error::BoardTiming);
        }
        let trim = RadioTrim::parse(bytes).map_err(|error| match error {
            TrimError::Checksum => Error::TrimChecksum,
            TrimError::Version | TrimError::UnsupportedCalibration => Error::TrimUnsupported,
        })?;
        if trim.tx_modulation_current > 0x3f
            || trim
                .tx_modulation_bands()
                .any(|(one, two)| !(1..=0x0fff).contains(&one) || !(1..=0x0fff).contains(&two))
        {
            return Err(Error::TrimUnsupported);
        }
        Ok(Self {
            timing: event_timing,
            trim,
        })
    }

    /// Board timing to be installed before submitting any event.
    #[must_use]
    pub const fn event_timing(&self) -> u32 {
        self.timing
    }
}

/// Validate the MCU and APB0 clock mux and dividers before touching the modem.
///
/// # Errors
/// Reports an unsupported selector or divider.
pub const fn validate_clock(select: u32, divide: u32) -> Result<(), Error> {
    if select & (7 | (1 << 6) | (1 << 11)) == 0 && divide & 0x30f == 0 {
        Ok(())
    } else {
        Err(Error::Clock)
    }
}

#[cfg(test)]
mod tests;
