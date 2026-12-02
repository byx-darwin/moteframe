//! Native radio and read-only STIG access, called only under exclusive ownership.
use super::{Error, RadioProfile, TRIM_BYTES, otp, validate_clock, validate_unit};
use core::ptr::{read_volatile, write_volatile};
use fr802x_common::radio::hardware;

fn word(address: usize) -> u32 {
    // SAFETY: Private calls supply aligned readable peripheral register addresses.
    unsafe { read_volatile(address as *const u32) }
}

fn set_word(address: usize, value: u32) {
    // SAFETY: Private calls supply aligned writable QSPI STIG register addresses.
    unsafe { write_volatile(address as *mut u32, value) };
}

struct SecurityRegion;
const QSPI: usize = 0xe00a_4000;
const COMMAND: usize = QSPI + 0x90;

fn wait_idle() -> Result<(), Error> {
    for _ in 0..32_768 {
        if word(COMMAND) & 3 == 0 && word(QSPI) >> 31 == 1 {
            return Ok(());
        }
    }
    Err(Error::FlashAccess)
}

impl otp::Reader for SecurityRegion {
    fn id(&mut self) -> Result<[u8; 3], Error> {
        // SAFETY: initialize_from_unit requires executing solely from SRAM with
        // exclusive QSPI ownership and suitable board power/command routing.
        unsafe { crate::flash::read_jedec_id() }.map_err(|e| match e {
            crate::flash::Error::InvalidId => Error::FlashIdentity,
            _ => Error::FlashAccess,
        })
    }

    fn read_eight(&mut self, address: u32) -> Result<[u8; 8], Error> {
        // P25Q80 0x48 with three address bytes, eight dummy clocks and
        // eight receive bytes. The preceding ID check selected this NOR.
        const SECURITY_READ: u32 = 0x48fa_0080;
        wait_idle()?;
        set_word(QSPI + 0x94, address);
        set_word(COMMAND, SECURITY_READ);
        set_word(COMMAND, SECURITY_READ | 1);
        wait_idle()?;
        let mut bytes = [0; 8];
        bytes[..4].copy_from_slice(&word(QSPI + 0xa0).to_le_bytes());
        bytes[4..].copy_from_slice(&word(QSPI + 0xa4).to_le_bytes());
        Ok(bytes)
    }
}

/// Start the radio with the original FT record from this physical unit.
///
/// # Safety
/// Caller owns the radio/packet RAM and clocks. Board qualification must
/// cover the external 24 MHz source, completed CP supply trims, single-reference
/// v2 analog/PA profile, baseband record format and all timing values for
/// this silicon. The image must execute from suitable memory throughout.
///
/// # Errors
/// Returns the first FT, clock, revision, PA or scheduler reset error.
pub unsafe fn initialize(profile: RadioProfile, unit_ft: &[u8; TRIM_BYTES]) -> Result<(), Error> {
    validate_clock(word(0xe005_3004), word(0xe005_3008))?;
    // SAFETY: the caller exclusively owns the qualified radio and clocks.
    unsafe { calibrate(profile, unit_ft) }
}

// Each entry has checked the clock before any command or RF access.
unsafe fn calibrate(profile: RadioProfile, unit_ft: &[u8; TRIM_BYTES]) -> Result<(), Error> {
    let trim = validate_unit(unit_ft)?;
    // SAFETY: Board ownership/qualification come from the caller. The common
    // driver checks the IP revision and actual PA selection before calibration.
    unsafe { hardware::start_calibrated::<true>(&trim, profile.event_timing()) }.map_err(|code| {
        match code {
            14 => Error::BasebandIdentity,
            17 => Error::PowerAmplifier,
            _ => Error::BasebandReset,
        }
    })
}

/// Read this unit's FT record from its identified P25Q80 and cold-start BLE.
///
/// # Safety
/// In addition to [`initialize`]'s requirements, all instructions, interrupt
/// paths and data must be in SRAM. The operator must qualify QSPI0 mode,
/// routing, clock and NOR state and exclude all other QSPI users, including
/// debugger reads and DMA. On timeout, stay in SRAM until QSPI is idle.
/// # Errors
/// Also reports an inaccessible QSPI or unsupported NOR without initializing RF.
pub unsafe fn initialize_from_unit(profile: RadioProfile) -> Result<(), Error> {
    let mut bytes = [0; TRIM_BYTES];
    otp::read(
        &mut SecurityRegion,
        (word(0xe005_3004), word(0xe005_3008)),
        &mut bytes,
    )?;
    // SAFETY: Original bytes were read from the caller's exclusively owned NOR.
    unsafe { calibrate(profile, &bytes) }
}

impl otp::Reader for crate::flash::xip::Reader {
    fn id(&mut self) -> Result<[u8; 3], Error> {
        Self::id(self).map_err(|why| match why {
            crate::flash::Error::InvalidId => Error::FlashIdentity,
            _ => Error::FlashAccess,
        })
    }
    fn read_eight(&mut self, address: u32) -> Result<[u8; 8], Error> {
        Ok(self.security_record(address))
    }
}

/// Cold-start BLE in an XIP application using the original on-unit FT bytes.
/// The command island stays in SRAM until QSPI is idle or the board stalls.
///
/// # Safety
/// Meet all conditions of [`initialize`] and [`crate::flash::read_jedec_id_xip`].
/// Install the safe vector table before entry. Exclude all other QSPI masters.
///
/// # Errors
/// Rejects a mismatched clock, execution context, NOR identity, trim or radio.
pub unsafe fn initialize_from_unit_xip(
    profile: RadioProfile,
    stall: extern "C" fn() -> !,
) -> Result<(), Error> {
    let clocks = (word(0xe005_3004), word(0xe005_3008));
    validate_clock(clocks.0, clocks.1)?;
    // SAFETY: the product owns the XIP guard, radio and complete SRAM fault path.
    let mut reader =
        unsafe { crate::flash::xip::Reader::open(stall) }.map_err(|_| Error::FlashAccess)?;
    let mut bytes = [0; TRIM_BYTES];
    otp::read(&mut reader, clocks, &mut bytes)?;
    // SAFETY: the matched NOR supplied the selected chip's original FT data.
    unsafe { calibrate(profile, &bytes) }
}

/// Reuse the board's qualified timing for an already calibrated scheduler.
/// # Safety
/// Caller owns this initialized baseband and discards every installed record.
/// # Errors
/// Returns a reset timeout from the controller.
pub unsafe fn reset_scheduler(profile: RadioProfile) -> Result<(), Error> {
    // SAFETY: The caller owns the live baseband and its packet RAM.
    unsafe { hardware::reset_scheduler(profile.event_timing()) }.map_err(|_| Error::BasebandReset)
}
