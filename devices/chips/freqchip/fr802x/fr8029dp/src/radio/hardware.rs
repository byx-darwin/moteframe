//! FR8029DP ownership and prerequisites for the common RF register backend.
use super::{Error, RadioProfile, validate_clock};
use fr802x_common::radio::hardware;

/// Apply the supported radio profile without accessing the unit's NOR.
///
/// # Safety
/// The caller owns the modem, baseband, exchange RAM, and their clocks. The
/// physical DP board must provide the documented stable 24 MHz clock, completed
/// supply trims, supported analog/PA configuration and a qualified event timing.
/// Obtain FT from this unit and stop the previous radio owner before entry.
///
/// # Errors
/// Rejects an incompatible clock, baseband revision, PA or failed reset.
pub unsafe fn initialize(profile: &RadioProfile) -> Result<(), Error> {
    // SAFETY: The clock registers are readable on the selected, powered DP
    // device, before enabling any radio block.
    let (select, divide) = unsafe {
        (
            (0xe005_3004 as *const u32).read_volatile(),
            (0xe005_3008 as *const u32).read_volatile(),
        )
    };
    validate_clock(select, divide)?;
    // SAFETY: The caller supplies exclusive ownership and the qualified board
    // profile. The shared routine checks the observed IP and PA before applying trim.
    unsafe { hardware::start_calibrated::<true>(&profile.trim, profile.timing) }.map_err(|code| {
        match code {
            14 => Error::BasebandIdentity,
            17 => Error::PowerAmplifier,
            _ => Error::BasebandReset,
        }
    })
}

/// Reset the scheduler after an unfinished scan event, using the same profile.
///
/// # Safety
/// The caller still owns the initialized baseband and will discard its records.
/// # Errors
/// Reports a scheduler reset that does not become idle.
pub unsafe fn reset_scheduler(profile: &RadioProfile) -> Result<(), Error> {
    // SAFETY: The caller retains exclusive ownership and the checked timing.
    unsafe { hardware::reset_scheduler(profile.timing) }.map_err(|_| Error::BasebandReset)
}
