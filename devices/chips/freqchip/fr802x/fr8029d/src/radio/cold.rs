//! FR8029D-specific OTP access and board-qualified scheduler timing.
use super::trim::{RadioTrim, TRIM_BYTES, TrimError};
use core::ptr::{read_volatile, write_volatile};
use fr802x_common::radio::hardware;
const QSPI: usize = 0xe00a_4000;
const EVENT_TIMING: u32 = 0x0140_00dc;
const QSPI_IDLE: u32 = 1 << 31;
const CMD_REGISTER: usize = QSPI + 0x90;
const CMD_BUSY: u32 = 3;
const JEDEC_READ: u32 = 0x9fa0_0000;
// P25Q80 Read Security Register, 3 address bytes, one dummy byte, 8 result bytes.
const SECURITY_READ: u32 = 0x48fa_0080;

#[cfg_attr(feature = "radio-xip", inline(always))]
fn read32(address: usize) -> u32 {
    // SAFETY: Private callers use aligned QSPI register addresses.
    unsafe { read_volatile(address as *const u32) }
}

#[cfg_attr(feature = "radio-xip", inline(always))]
fn write32(address: usize, value: u32) {
    // SAFETY: Private callers use aligned writable chip registers.
    unsafe { write_volatile(address as *mut u32, value) };
}

/// Load factory RF trim and initialize the FR8029D modem and baseband.
///
/// `WAIT_FOR_IDLE` keeps execution in SRAM on a busy timeout. `MASK_IRQ`
/// excludes interrupt handlers during the trim read.
///
/// # Safety
///
/// The caller owns the FR8029D radio, modem, clocks and QSPI during boot.
/// Enable `radio-xip` and load the SRAM command from the image before calling
/// from Flash. The caller must also make exception paths safe during QSPI access.
///
/// # Errors
///
/// Returns a startup error if the clock, identity, trim or reset is invalid.
pub unsafe fn initialize<const WAIT_FOR_IDLE: bool, const MASK_IRQ: bool>() -> Result<(), u32> {
    let trim = read_trim::<WAIT_FOR_IDLE, MASK_IRQ>()?;
    // SAFETY: This is the FR8029D cold profile qualified on the EVB.
    unsafe { hardware::start_calibrated::<false>(&trim, EVENT_TIMING) }
}

/// Reset the scheduler and clear its packet RAM.
///
/// # Safety
///
/// Only the exclusive radio owner may reset the baseband. All outstanding
/// descriptors become invalid.
///
/// # Errors
///
/// Returns the baseband reset timeout.
#[inline]
pub unsafe fn configure_baseband() -> Result<(), u32> {
    // SAFETY: The caller owns the scheduler and has discarded old records.
    unsafe { hardware::reset_scheduler(EVENT_TIMING) }
}

// The XIP build must keep polling inside the SRAM-resident transaction.
#[cfg_attr(feature = "radio-xip", inline(always), allow(clippy::inline_always))]
fn wait_register(address: usize, mask: u32, value: u32) -> bool {
    (0..32_768).any(|_| read32(address) & mask == value)
}

fn qspi_command<const WAIT_FOR_IDLE: bool, const MASK_IRQ: bool>(command: u32) -> Result<(), u32> {
    // The caller selects masking when its scheduler can interrupt the XIP image.
    if MASK_IRQ {
        critical_section::with(|_| qspi_transaction::<WAIT_FOR_IDLE>(command))
    } else {
        qspi_transaction::<WAIT_FOR_IDLE>(command)
    }
}

// XIP cannot fetch instructions while a QSPI software transaction is active.
#[cfg_attr(feature = "radio-xip", unsafe(link_section = ".ramfunc.qspi"))]
#[inline(never)]
fn qspi_transaction<const WAIT_FOR_IDLE: bool>(command: u32) -> Result<(), u32> {
    if !wait_register(QSPI, QSPI_IDLE, QSPI_IDLE) || !wait_register(CMD_REGISTER, CMD_BUSY, 0) {
        return Err(10);
    }
    write32(CMD_REGISTER, command);
    write32(CMD_REGISTER, command | 1);
    if !wait_register(CMD_REGISTER, CMD_BUSY, 0) {
        // On timeout the Flash caller still cannot be fetched until the command ends.
        if WAIT_FOR_IDLE {
            while read32(CMD_REGISTER) & CMD_BUSY != 0 {
                core::hint::spin_loop();
            }
        }
        return Err(10);
    }
    Ok(())
}

fn read_trim<const WAIT_FOR_IDLE: bool, const MASK_IRQ: bool>() -> Result<RadioTrim, u32> {
    qspi_command::<WAIT_FOR_IDLE, MASK_IRQ>(JEDEC_READ)?;
    if read32(QSPI + 0xa0) & 0xff_ffff != 0x14_60_85 {
        return Err(11);
    }

    let mut record = [0; TRIM_BYTES];
    #[expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "preserve the QSPI loop on ARM; array chunks change the image on Rust 1.100.1"
    )]
    for (index, pair) in record.chunks_exact_mut(8).enumerate() {
        write32(
            QSPI + 0x94,
            0x1000 + u32::try_from(index * 8).map_err(|_| 10_u32)?,
        );
        qspi_command::<WAIT_FOR_IDLE, MASK_IRQ>(SECURITY_READ)?;
        pair[..4].copy_from_slice(&read32(QSPI + 0xa0).to_le_bytes());
        pair[4..].copy_from_slice(&read32(QSPI + 0xa4).to_le_bytes());
    }
    RadioTrim::parse(&record).map_err(|error| match error {
        TrimError::Checksum => 12,
        TrimError::Version | TrimError::UnsupportedCalibration => 13,
    })
}
