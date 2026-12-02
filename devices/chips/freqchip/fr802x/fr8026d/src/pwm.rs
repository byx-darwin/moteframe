//! Muted-by-default 2 kHz, 50% duty PWM_4 on the bonded PB4/AF5 route.

/// The physical GPIO pad reserved by this waveform.
pub const PIN: crate::gpio::Pin = crate::gpio::Pin::Pb4;

/// Configure PB4 as an inactive-low PWM_4 output.
///
/// # Safety
/// Use on FR8026D with a 24 MHz crystal. Exclusively own PB4, PWM_4,
/// PWM group 1 and its clock source and divider. Driving PB4 low and
/// subsequently enabling this waveform must be safe. Serialize shared
/// clock, GPIO, pad and PWM register updates.
#[cfg(target_arch = "arm")]
pub unsafe fn initialize_pb4() -> Result<(), crate::gpio::OutputLocked> {
    // SAFETY: The caller reserved PB4 and PWM group 1. Configure and mute
    // the waveform before handing off the inactive output to the PWM block.
    unsafe {
        crate::gpio::configure_output(PIN, false)?;
        fr802x_common::pwm::initialize_channel4();
        crate::gpio::route_pwm4();
    }
    Ok(())
}

/// Enable or mute the configured PB4 waveform.
///
/// # Safety
/// The same foreground must own the initialized output, shared PWM group and
/// clocks. Keep PB4 on this route and serialize shared PWM register updates.
#[cfg(target_arch = "arm")]
pub unsafe fn set_pb4(enabled: bool) {
    // SAFETY: The caller retains exclusive ownership of the configured channel.
    unsafe { fr802x_common::pwm::set_channel4(enabled) };
}
