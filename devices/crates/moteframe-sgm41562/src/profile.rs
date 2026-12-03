// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Host-supervised charging on the B variant, SGM41562A/B datasheet, January 2022, pp. 20–25.
use super::{CEB, Error, REG_CONTROL, Sgm41562b, Status, WATCHDOG};
use moteframe_i2c::controller::{ControllerError, SpecialAddressController};

const REGISTERS: [u8; 8] = [0, 2, 3, 4, 5, 6, 7, 10];

/// Board-qualified register image. Electrical limits must be qualified for the actual cell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChargeProfile([u8; 8]);

/// The first failed operation. A write fault or withdrawn gate may require explicit inhibition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    /// Underlying I²C or device identity/observation error.
    Device(Error),
    /// The requested image violates the supervised charging safeguards.
    InvalidProfile,
    /// Charging was enabled when an inhibited device was required.
    InhibitRequired,
    /// A register differed from the expected qualified configuration.
    Readback {
        /// Register address of the first difference.
        register: u8,
    },
    /// The caller's live power/thermal/ownership interlock changed.
    GateChanged,
}
impl From<Error> for ProfileError {
    fn from(value: Error) -> Self {
        Self::Device(value)
    }
}
impl From<ControllerError> for ProfileError {
    fn from(value: ControllerError) -> Self {
        Self::Device(Error::Bus(value))
    }
}
impl ChargeProfile {
    /// Construct a supervised profile for REG00/02/03/04/05/06/07/0A in this order.
    /// Requires termination, safety timer, active watchdog, battery NTC and normal current scale.
    /// No I²C access. The board owns charge, input and thermal limits.
    /// # Errors
    /// Rejects reset commands, unsupported current codes, disabled protections or switch mode.
    pub const fn from_registers(image: [u8; 8]) -> Result<Self, ProfileError> {
        let [_, current, preterm, _, timer, thermal, ntc, misc] = image;
        if current > 56
            || preterm >> 4 == 0
            || timer & 0x19 != 0x18
            || timer & WATCHDOG == 0
            || thermal & 0xa0 != 0x80
            || ntc & 0xc0 != 0x80
            || misc & !0x04 != 0
        {
            return Err(ProfileError::InvalidProfile);
        }
        Ok(Self(image))
    }
}

impl Sgm41562b {
    fn require_inhibited(
        &self,
        bus: &mut impl SpecialAddressController,
    ) -> Result<u8, ProfileError> {
        let reg = self.read_register(bus, REG_CONTROL)?;
        if reg & CEB == 0 {
            return Err(ProfileError::InhibitRequired);
        }
        Ok(reg)
    }
    fn match_register(
        &self,
        bus: &mut impl SpecialAddressController,
        register: u8,
        expected: u8,
    ) -> Result<(), ProfileError> {
        // REG0A bits 7:5 are the read-only address straps. Compare every writable bit.
        let mask = if register == 10 { 0x1f } else { 0xff };
        if self.read_register(bus, register)? & mask != expected {
            return Err(ProfileError::Readback { register });
        }
        Ok(())
    }
    fn match_profile(
        &self,
        bus: &mut impl SpecialAddressController,
        profile: ChargeProfile,
    ) -> Result<(), ProfileError> {
        for (register, expected) in REGISTERS.into_iter().zip(profile.0) {
            self.match_register(bus, register, expected)?;
        }
        Ok(())
    }
    /// Check identity and inhibition, then write and verify each qualified register once.
    /// # Errors
    /// Stops at the first failed transfer or readback. The caller owns recovery after a partial apply.
    pub fn apply_profile(
        &self,
        bus: &mut impl SpecialAddressController,
        profile: &ChargeProfile,
    ) -> Result<(), ProfileError> {
        self.check_device_id(bus)?;
        self.require_inhibited(bus)?;
        for (register, expected) in REGISTERS.into_iter().zip(profile.0) {
            bus.write_special(self.address, &[register, expected])?;
            self.match_register(bus, register, expected)?;
        }
        Ok(())
    }
    /// Read back the qualified image without changing the charge-enable state or clearing faults.
    /// # Errors
    /// Returns the first bus, identity or configuration error.
    pub fn verify_profile(
        &self,
        bus: &mut impl SpecialAddressController,
        profile: &ChargeProfile,
    ) -> Result<(), ProfileError> {
        self.check_device_id(bus)?;
        self.match_profile(bus, *profile)
    }
    /// Verify inhibition and the full image. Read status/fault once. A bad input or fault
    /// returns its status with charging still inhibited. For good input, sample the caller's
    /// live interlock around the CEB write and readback. The owner must explicitly inhibit
    /// after any uncertain write or changed gate and retain the first failure for diagnosis.
    /// # Errors
    /// Returns the first transfer, verification or live interlock failure. Never replays a write.
    pub fn enable_verified(
        &self,
        bus: &mut impl SpecialAddressController,
        profile: &ChargeProfile,
        mut permitted: impl FnMut() -> bool,
    ) -> Result<Status, ProfileError> {
        self.check_device_id(bus)?;
        self.require_inhibited(bus)?;
        self.match_profile(bus, *profile)?;
        let status = self.status(bus)?;
        if !status.power_good() || status.has_fault() {
            return Ok(status);
        }
        if !permitted() {
            return Err(ProfileError::GateChanged);
        }
        let control = self.require_inhibited(bus)?;
        if !permitted() {
            return Err(ProfileError::GateChanged);
        }
        bus.write_special(self.address, &[REG_CONTROL, control & !CEB])?;
        self.match_register(bus, REG_CONTROL, control & !CEB)?;
        if !permitted() {
            return Err(ProfileError::GateChanged);
        }
        Ok(status)
    }
    /// Verify the qualified charge-current register and issue precisely one watchdog pulse.
    /// The caller supervises the service deadline and verifies the other settings.
    /// # Errors
    /// Returns the first error. A failed pulse write has uncertain effect and is never replayed.
    pub fn feed_watchdog(
        &self,
        bus: &mut impl SpecialAddressController,
        profile: &ChargeProfile,
        mut permitted: impl FnMut() -> bool,
    ) -> Result<(), ProfileError> {
        self.check_device_id(bus)?;
        self.match_register(bus, 2, profile.0[1])?;
        if !permitted() {
            return Err(ProfileError::GateChanged);
        }
        bus.write_special(self.address, &[2, profile.0[1] | 0x40])?;
        if !permitted() {
            return Err(ProfileError::GateChanged);
        }
        Ok(())
    }
}
