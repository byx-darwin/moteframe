//! Single external PC1 (mux 19) analog measurements on FR8026D QFN32.
pub use fr802x_common::battery::{AdcError, Error};

/// Exclusive owner of the analog pad and converter. On an uncertain restore the handle
/// refuses further measurements; recover the domain before obtaining a new handle.
#[cfg(target_arch = "arm")]
#[derive(Debug)]
pub struct Pc1Adc {
    fault: Option<AdcError>,
}
#[cfg(target_arch = "arm")]
impl Pc1Adc {
    /// Release the PC1 pad into high impedance with digital sensing and pulls disabled.
    /// # Safety
    /// Run on the indicated chip. Own PC1, the PMU analog registers, SARADC and ASP for the
    /// handle lifetime. Serialize clock changes in one foreground and all serial PMU
    /// transactions with the common critical section. Keep other analog users and DMA
    /// out of the conversion and provide a stable 24 MHz
    /// reference. Supply a qualified external voltage range and settling time.
    /// # Errors
    /// Returns the GPIO lock error if the required passive pad configuration cannot be applied.
    pub unsafe fn claim() -> Result<Self, crate::gpio::OutputLocked> {
        // SAFETY: all pad/clock writes are covered by the board's exclusive claim.
        unsafe {
            crate::gpio::float_analog(crate::gpio::Pin::Pc1)?;
        }
        Ok(Self { fault: None })
    }
    /// Perform one bounded conversion. Returns an uncalibrated unsigned 12-bit code.
    /// # Errors
    /// Preserve the first failure and power restoration state.
    pub fn read(&mut self) -> Result<u16, AdcError> {
        if let Some(e) = self.fault {
            return Err(e);
        }
        // SAFETY: claim owns both the passive pad and complete analog path for this lifetime.
        let result = unsafe { fr802x_common::battery::read_pc1() };
        if let Err(e) = result
            && e.restore_uncertain
        {
            self.fault = Some(e);
        }
        result
    }
}
