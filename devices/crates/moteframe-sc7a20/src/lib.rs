// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Polled SC7A20 accelerometer sampling over a shared I²C controller.
//!
//! Board code selects I²C with CS high and supplies the address from the SDO
//! strap (high or floating: 0x19, low: 0x18). A low SDO strap also requires
//! board setup of the internal SDO pull-up per the fitted silicon's documentation.
//! This driver leaves pull-ups and the factory calibration registers alone.

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

const WHO_AM_I: u8 = 0x0f;
const DEVICE_ID: u8 = 0x11;
const CTRL1: u8 = 0x20;
const CTRL4: u8 = 0x23;
const STATUS: u8 = 0x27;
const XYZ_BURST: u8 = 0xa8;
const NORMAL_25HZ_XYZ: u8 = 0x37;
const BDU_2G_LITTLE_ENDIAN: u8 = 0x80;
const ALL_AXES_READY: u8 = 0x0f;
const XYZ_OVERRUN: u8 = 0x80;

/// A sample in the sensor's own axis order. At ±2 g, 256 counts represent 1 g.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// X-axis acceleration in signed 10-bit counts.
    pub x: i16,
    /// Y-axis acceleration in signed 10-bit counts.
    pub y: i16,
    /// Z-axis acceleration in signed 10-bit counts.
    pub z: i16,
    /// The preceding status read reported that new data had overwritten unread data.
    pub overrun: bool,
}

impl fmt::Debug for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sample")
            .field("overrun", &self.overrun)
            .finish_non_exhaustive()
    }
}

/// Transfer, identification or configuration failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The controller rejected or failed a transfer.
    Bus(ControllerError),
    /// `WHO_AM_I` returned the enclosed byte instead of 0x11.
    UnexpectedId(u8),
    /// `CTRL_REG1` holds the enclosed active mode, which this driver cannot adopt.
    NotPoweredDown(u8),
    /// The target's control-register contents do not match the requested mode.
    ConfigurationMismatch {
        /// Eight-bit register pointer.
        register: u8,
        /// Requested register value.
        expected: u8,
        /// Register value read from the target.
        actual: u8,
    },
    /// No successful startup has established the sample format.
    NotStarted,
}

impl From<ControllerError> for Error {
    fn from(error: ControllerError) -> Self {
        Self::Bus(error)
    }
}

/// Access to one SC7A20 identified by a board-supplied seven-bit address.
pub struct Sc7a20 {
    address: NormalAddress7,
    started: bool,
}

impl fmt::Debug for Sc7a20 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sc7a20")
            .field("started", &self.started)
            .finish_non_exhaustive()
    }
}

impl Sc7a20 {
    /// Selects the device without touching the bus.
    #[must_use]
    pub const fn new(address: NormalAddress7) -> Self {
        Self {
            address,
            started: false,
        }
    }

    /// Starts normal-mode XYZ sampling at 25 Hz and ±2 g with block data update.
    ///
    /// Call after power-on initialization with the FIFO in bypass and other
    /// registers at reset defaults. The caller owns power sequencing and
    /// exclusive register configuration. The digital low-pass filter stays off.
    ///
    /// On an explicit retry, a target already in the requested mode is
    /// recognized by reading both control registers without repeating writes.
    /// Other active rates are rejected: transitions from a running lower rate
    /// to a higher rate require a separate 0x97 intermediate setting.
    /// Reinitialize after a sensor power cycle or reset.
    ///
    /// # Errors
    /// Reports the first bus error, unexpected device ID, conflicting mode, or
    /// failed readback. A failed write may have reached the device.
    pub fn start_25hz(&mut self, bus: &mut impl Controller) -> Result<(), Error> {
        self.started = false;
        let id = self.read_register(bus, WHO_AM_I)?;
        if id != DEVICE_ID {
            return Err(Error::UnexpectedId(id));
        }
        let ctrl1 = self.read_register(bus, CTRL1)?;
        if ctrl1 == NORMAL_25HZ_XYZ {
            self.verify_register(bus, CTRL4, BDU_2G_LITTLE_ENDIAN)?;
        } else {
            if ctrl1 & 0xf0 != 0 {
                return Err(Error::NotPoweredDown(ctrl1));
            }
            for (register, value) in [(CTRL4, BDU_2G_LITTLE_ENDIAN), (CTRL1, NORMAL_25HZ_XYZ)] {
                bus.write(self.address, &[register, value])?;
                self.verify_register(bus, register, value)?;
            }
        }
        self.started = true;
        Ok(())
    }

    /// Polls once for a complete XYZ conversion. Returns `Ok(None)` until all
    /// four data-ready bits are set, including during startup.
    /// A complete sample uses one repeated-START burst of six output bytes.
    ///
    /// # Errors
    /// Returns [`Error::NotStarted`] if startup has not succeeded. Propagates
    /// status or burst transfer failures and discards any partial sample.
    pub fn read_sample(&self, bus: &mut impl Controller) -> Result<Option<Sample>, Error> {
        if !self.started {
            return Err(Error::NotStarted);
        }
        let status = self.read_register(bus, STATUS)?;
        if status & ALL_AXES_READY != ALL_AXES_READY {
            return Ok(None);
        }
        let mut bytes = [0; 6];
        bus.write_read(self.address, &[XYZ_BURST], &mut bytes)?;
        let [xl, xh, yl, yh, zl, zh] = bytes;
        Ok(Some(Sample {
            x: i16::from_le_bytes([xl, xh]) >> 6,
            y: i16::from_le_bytes([yl, yh]) >> 6,
            z: i16::from_le_bytes([zl, zh]) >> 6,
            overrun: status & XYZ_OVERRUN != 0,
        }))
    }

    fn read_register(&self, bus: &mut impl Controller, register: u8) -> Result<u8, Error> {
        let mut byte = [0];
        bus.write_read(self.address, &[register], &mut byte)?;
        Ok(byte[0])
    }

    fn verify_register(
        &self,
        bus: &mut impl Controller,
        register: u8,
        expected: u8,
    ) -> Result<(), Error> {
        let actual = self.read_register(bus, register)?;
        if actual == expected {
            Ok(())
        } else {
            Err(Error::ConfigurationMismatch {
                register,
                expected,
                actual,
            })
        }
    }
}
