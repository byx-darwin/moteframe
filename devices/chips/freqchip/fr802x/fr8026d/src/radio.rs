//! FR8026D cold-start contract for the 24 MHz QFN32 design and the
//! 0x1949_1001 BLE baseband. The board provides its qualified event timing.
#[cfg(target_arch = "arm")]
pub use fr802x_common::radio::hardware::{
    arm_slot, clear_completed_event, clock, clock_snapshot, event_end_pending, packet_byte,
    packet_halfword, packet_word, pending_slot, scheduler_fault, set_packet_byte,
    set_packet_halfword, set_phy, set_rx_queue, submit_slot, take_event_end, write_record,
};
use fr802x_common::radio::trim::{RadioTrim, TRIM_BYTES, TrimError};
pub use fr802x_common::radio::{
    CLOCK_MASK, IRQ_EVENT_END, IRQ_STATUS, PACKET_RAM, SLOT_STRIDE, encryption, phy_control_word,
    records,
};
#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(target_arch = "arm")]
pub use hardware::{initialize, initialize_from_unit, initialize_from_unit_xip, reset_scheduler};

#[cfg(any(test, target_arch = "arm"))]
mod otp;

/// A rejected board profile or hardware prerequisite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    /// QSPI is unavailable, incorrectly configured or timed out.
    FlashAccess = 10,
    /// The fitted NOR lacks the supported P25Q80 security-register contract.
    FlashIdentity = 11,
    /// The baseband did not reset.
    BasebandReset = 16,
    /// The modem uses the unsupported CMOS PA configuration.
    PowerAmplifier = 17,
    /// The expected 0x1949_1001 baseband revision was not visible.
    BasebandIdentity = 19,
    /// The board did not supply a valid scheduler timing word.
    BoardProfile = 18,
    /// Clock tree outside the supported undivided 24 MHz configuration.
    Clock = 14,
    /// Corrupt FT bytes.
    Checksum = 12,
    /// Unsupported calibration version, modulation shape or PA range.
    UnsupportedTrim = 13,
}

/// Timing qualified by the board owner for the supported baseband profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RadioProfile(u32);

impl RadioProfile {
    /// Decode a board-provided eight-digit hexadecimal timing word.
    /// # Errors
    /// Returns a profile error for missing, malformed or erased values.
    pub const fn from_board_timing(digits: Option<&str>) -> Result<Self, Error> {
        let Some(text) = digits else {
            return Err(Error::BoardProfile);
        };
        let bytes = text.as_bytes();
        if bytes.len() != 8 {
            return Err(Error::BoardProfile);
        }
        let mut timing = 0_u32;
        let mut index = 0;
        while index < bytes.len() {
            let nibble = match bytes[index] {
                byte @ b'0'..=b'9' => byte - b'0',
                byte @ b'a'..=b'f' => byte - b'a' + 10,
                byte @ b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(Error::BoardProfile),
            };
            timing = (timing << 4) | (nibble as u32);
            index += 1;
        }
        if matches!(timing, 0 | u32::MAX) {
            return Err(Error::BoardProfile);
        }
        Ok(Self(timing))
    }

    /// Timing word installed before the first scheduled event and on reset.
    #[must_use]
    pub const fn event_timing(self) -> u32 {
        self.0
    }
}

/// Check MCU and APB0 selectors/dividers before touching the radio.
///
/// # Errors
/// Returns a clock error for a non-nominal MCU source, MCU divider or APB0 divider.
pub const fn validate_clock(select: u32, divide: u32) -> Result<(), Error> {
    if select & (7 | (1 << 6) | (1 << 11)) == 0 && divide & 0x30f == 0 {
        Ok(())
    } else {
        Err(Error::Clock)
    }
}

/// Validate the original on-unit OTP bytes before writing either PHY bank.
///
/// # Errors
/// Rejects an invalid CRC, unsupported FT version/shape, or a derived 1M/2M
/// modulation value outside its hardware register. See the SDK v0.3.6
/// `frf24_mdm_cfg.c` BLE register field descriptions.
pub fn validate_unit(bytes: &[u8; TRIM_BYTES]) -> Result<RadioTrim, Error> {
    let trim = RadioTrim::parse(bytes).map_err(|error| match error {
        TrimError::Checksum => Error::Checksum,
        TrimError::Version | TrimError::UnsupportedCalibration => Error::UnsupportedTrim,
    })?;
    if trim.tx_modulation_current > 0x3f
        || trim
            .tx_modulation_bands()
            .any(|(one, two)| !(1..=0x0fff).contains(&one) || !(1..=0x0fff).contains(&two))
    {
        return Err(Error::UnsupportedTrim);
    }
    Ok(trim)
}
