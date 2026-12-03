// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Synchronous SGM41562B charger control and status on a dedicated I²C bus.
//! Register definitions follow the SGM41562A/B datasheet (January 2022),
//! pp. 17–18, 20, 22, 24–25 and 27. The target uses the default seven-bit address 0x03.
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use moteframe_i2c::SpecialAddress7;
use moteframe_i2c::controller::{ControllerError, SpecialAddressController};

const REG_CONTROL: u8 = 0x01;
const REG_TIMER: u8 = 0x05;
const WATCHDOG: u8 = 0b0110_0000;
const REG_STATUS: u8 = 0x08;
const REG_FAULT: u8 = 0x09;
const REG_DEVICE_ID: u8 = 0x0b;
const DEVICE_ID_B: u8 = 0x00;
const CEB: u8 = 1 << 3;

/// An operation failed or did not establish the requested state.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Error {
    /// The controller failed; a write may already have reached the target.
    Bus(ControllerError),
    /// REG09 failed after REG08 was successfully observed.
    FaultRead {
        /// Complete REG08, including the possibly read-cleared watchdog indication.
        status: u8,
        /// Failure of the subsequent REG09 transfer.
        source: ControllerError,
    },
    /// REG0B returned a device ID other than that of the B variant.
    UnexpectedDeviceId(u8),
    /// REG01 readback reported charging enabled after the disable write.
    ChargeDisableNotConfirmed,
    /// REG05 readback still reported an active watchdog timer.
    WatchdogDisableNotConfirmed,
}

impl From<ControllerError> for Error {
    fn from(source: ControllerError) -> Self {
        Self::Bus(source)
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(error) => f.debug_tuple("Bus").field(error).finish(),
            Self::FaultRead { source, .. } => f
                .debug_struct("FaultRead")
                .field("source", source)
                .finish_non_exhaustive(),
            Self::UnexpectedDeviceId(id) => f.debug_tuple("UnexpectedDeviceId").field(id).finish(),
            Self::WatchdogDisableNotConfirmed => f.write_str("WatchdogDisableNotConfirmed"),
            Self::ChargeDisableNotConfirmed => f.write_str("ChargeDisableNotConfirmed"),
        }
    }
}

/// Charging phase reported in REG08 bits 4:3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChargeState {
    /// No active charge cycle.
    NotCharging,
    /// Pre-charge.
    Precharge,
    /// Charging.
    Charging,
    /// Charge cycle completed.
    ChargeDone,
}

/// Two consecutive register observations, in REG08 then REG09 order.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Status {
    reg08: u8,
    reg09: u8,
}

impl Status {
    /// Entire REG08 byte, including current-limit configuration bits.
    #[must_use]
    pub const fn raw_status(self) -> u8 {
        self.reg08
    }

    /// Entire REG09 byte, including shipping-mode deglitch configuration.
    #[must_use]
    pub const fn raw_fault(self) -> u8 {
        self.reg09
    }

    /// Reports whether the input power source is good (`PG_STAT`).
    #[must_use]
    pub const fn power_good(self) -> bool {
        self.reg08 & 0x02 != 0
    }

    /// Decodes `CHG_STAT`.
    #[must_use]
    pub const fn charge_state(self) -> ChargeState {
        match (self.reg08 >> 3) & 0x03 {
            0 => ChargeState::NotCharging,
            1 => ChargeState::Precharge,
            2 => ChargeState::Charging,
            _ => ChargeState::ChargeDone,
        }
    }

    /// True if REG08 reports watchdog expiration or REG09 reports any fault.
    #[must_use]
    pub const fn has_fault(self) -> bool {
        self.reg08 & 0x80 != 0 || self.reg09 & 0x3f != 0
    }
}

impl fmt::Debug for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Status")
            .field("power_good", &self.power_good())
            .field("charge_state", &self.charge_state())
            .field("has_fault", &self.has_fault())
            .finish_non_exhaustive()
    }
}

/// A charger at an explicitly assigned special address on a closed bus.
pub struct Sgm41562b {
    address: SpecialAddress7,
}

impl fmt::Debug for Sgm41562b {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sgm41562b").finish_non_exhaustive()
    }
}

impl Sgm41562b {
    /// Constructs a handle without bus I/O. The board supplies the address.
    #[must_use]
    pub const fn new(address: SpecialAddress7) -> Self {
        Self { address }
    }

    /// Identifies the B variant, sets CEB in REG01 preserving other bits,
    /// and reads REG01 back to confirm CEB is set.
    ///
    /// # Errors
    /// Returns the first bus error, an unexpected ID, or a failed readback.
    pub fn disable_charging(&self, bus: &mut impl SpecialAddressController) -> Result<(), Error> {
        self.check_device_id(bus)?;
        let control = self.read_register(bus, REG_CONTROL)?;
        bus.write_special(self.address, &[REG_CONTROL, control | CEB])?;
        if self.read_register(bus, REG_CONTROL)? & CEB == 0 {
            return Err(Error::ChargeDisableNotConfirmed);
        }
        Ok(())
    }

    /// Identifies the B variant and clears REG05 watchdog bits 6:5, preserving
    /// the other settings, including the independent charge safety timer.
    /// Always writes REG05 before readback, even if those bits already read
    /// zero. The write matters when leaving monitor mode after a VIN change.
    /// Reapply the intended configuration after a power or mode transition.
    ///
    /// # Errors
    /// Returns the first bus error, an unexpected ID or an unconfirmed watchdog setting.
    pub fn disable_watchdog(&self, bus: &mut impl SpecialAddressController) -> Result<(), Error> {
        self.check_device_id(bus)?;
        let timer = self.read_register(bus, REG_TIMER)?;
        bus.write_special(self.address, &[REG_TIMER, timer & !WATCHDOG])?;
        if self.read_register(bus, REG_TIMER)? & WATCHDOG != 0 {
            return Err(Error::WatchdogDisableNotConfirmed);
        }
        Ok(())
    }

    /// Reads REG08 and REG09 once each. Reading a register can clear previously
    /// latched faults whose causes have ended; NTC faults report current state.
    ///
    /// # Errors
    /// Returns [`Error::Bus`] on the first read or [`Error::FaultRead`] on the
    /// second. The latter preserves the complete REG08 value because a second
    /// read of REG08 might no longer report the same watchdog indication.
    pub fn status(&self, bus: &mut impl SpecialAddressController) -> Result<Status, Error> {
        let reg08 = self.read_register(bus, REG_STATUS)?;
        let reg09 = self
            .read_register(bus, REG_FAULT)
            .map_err(|source| Error::FaultRead {
                status: reg08,
                source,
            })?;
        Ok(Status { reg08, reg09 })
    }

    fn check_device_id(&self, bus: &mut impl SpecialAddressController) -> Result<(), Error> {
        let id = self.read_register(bus, REG_DEVICE_ID)?;
        if id != DEVICE_ID_B {
            return Err(Error::UnexpectedDeviceId(id));
        }
        Ok(())
    }

    fn read_register(
        &self,
        bus: &mut impl SpecialAddressController,
        register: u8,
    ) -> Result<u8, ControllerError> {
        let mut value = [0];
        bus.write_read_special(self.address, &[register], &mut value)?;
        Ok(value[0])
    }
}

mod profile;
pub use profile::{ChargeProfile, ProfileError};
