// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Register transactions for the Broadic BD1866 optical front end.
//!
//! The BD1866 datasheet, REV 1.0.1, pp. 8–9 specifies the 7-bit address
//! `0x40` and the byte-level I²C framing. Its PDF SHA-256 is
//! `96b575a26ae141607c97436cc4c1d3efdcf61335c926e57d92ba64e0fa5eff2c`.

#![no_std]
#![forbid(unsafe_code)]

use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

const ADDRESS: NormalAddress7 = {
    let Ok(address) = NormalAddress7::new(0x40) else {
        panic!("BD1866 uses an ordinary seven-bit address");
    };
    address
};

/// Register access to a BD1866 at its fixed 7-bit address `0x40`.
#[derive(Debug, Default)]
pub struct Bd1866;

impl Bd1866 {
    /// Constructs a handle without bus I/O.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Fills `out` with the original bytes from the requested 8-bit register
    /// index. The controller performs one combined write/read with a repeated
    /// START, a NACK on the final byte, and a single STOP.
    ///
    /// Call once the board has powered the target and made the bus ready. The
    /// caller selects an appropriate register and byte count for the target's
    /// current state. The count must fit the controller's transfer limit.
    ///
    /// # Errors
    /// An empty buffer returns [`ControllerError::InvalidLength`] before bus
    /// access. A controller error is returned unchanged and the receive buffer
    /// is zeroed to discard any partial transfer. Use `out` only on success.
    pub fn read_register(
        &self,
        bus: &mut impl Controller,
        register: u8,
        out: &mut [u8],
    ) -> Result<(), ControllerError> {
        if out.is_empty() {
            return Err(ControllerError::InvalidLength);
        }
        let result = bus.write_read(ADDRESS, &[register], out);
        if result.is_err() {
            out.fill(0);
        }
        result
    }

    /// Sends the 8-bit register index and one data byte in a single write with
    /// STOP. Call once the board has powered the target and made the bus ready,
    /// and the selected register is writable in the target's current state.
    ///
    /// # Errors
    /// Returns the controller error unchanged. The value may have reached the
    /// target on error. Bus recovery and any follow-up are the caller's decision.
    pub fn write_register(
        &self,
        bus: &mut impl Controller,
        register: u8,
        value: u8,
    ) -> Result<(), ControllerError> {
        bus.write(ADDRESS, &[register, value])
    }

    /// Send one register index followed by a nonempty block in a single write
    /// ending with STOP. The caller supplies a scratch buffer for the prefix
    /// and bytes, chooses a writable register span, and meets the controller's
    /// transfer limit. This method does not interpret the block.
    ///
    /// # Errors
    /// Empty input or insufficient scratch space returns `InvalidLength` without
    /// any bus access. The controller error is returned unchanged. On failure,
    /// the device may have accepted part of the block. Recovery and any further
    /// writes belong to the caller.
    pub fn write_registers(
        &self,
        bus: &mut impl Controller,
        register: u8,
        data: &[u8],
        scratch: &mut [u8],
    ) -> Result<(), ControllerError> {
        if data.is_empty() {
            return Err(ControllerError::InvalidLength);
        }
        let len = data
            .len()
            .checked_add(1)
            .ok_or(ControllerError::InvalidLength)?;
        let frame = scratch
            .get_mut(..len)
            .ok_or(ControllerError::InvalidLength)?;
        frame[0] = register;
        frame[1..].copy_from_slice(data);
        bus.write(ADDRESS, frame)
    }
}
