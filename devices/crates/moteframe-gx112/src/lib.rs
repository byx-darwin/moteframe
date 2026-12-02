// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Temperature-register reads for the Galaxy-CAS GX112S and GX112D.
//!
//! Register formats and transfer timing follow the [GX112 datasheet, V1.4,
//! August 2024], pp. 7–8, 11–12 and 14–15. The SHA-256 of the 23-page English
//! PDF is `44b38d392e1ec25d3b865d36daee57a38147d67f330323705e7517e3e898438b`.
//!
//! [GX112 datasheet, V1.4, August 2024]: https://atta.szlcsc.com/upload/public/pdf/source/20241128/594ACC401C650A66D63E2A092DAA4FBC.pdf

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

/// A GX112 at the address selected by its ADD0 pin.
pub struct Gx112 {
    address: NormalAddress7,
}

impl fmt::Debug for Gx112 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gx112").finish_non_exhaustive()
    }
}

impl Gx112 {
    /// Selects the target without performing any bus operations.
    ///
    /// ADD0 tied to GND, V+, SDA or SCL selects the 7-bit address
    /// `0x48`, `0x49`, `0x4A` or `0x4B`, respectively.
    #[must_use]
    pub const fn new(address: NormalAddress7) -> Self {
        Self { address }
    }

    /// Returns the latest temperature as a signed count of 1/16 °C.
    ///
    /// The caller must allow a conversion to finish after power-up or reset:
    /// the register reads zero until then, indistinguishable from 0 °C. The
    /// default is continuous conversion at 4 Hz. This reads the stored result
    /// in either normal or extended format, including during shutdown.
    ///
    /// A STOP separates the pointer write and the two-byte read (figure 6).
    /// Keep exclusive access to this target across both transfers. In
    /// interrupt mode a register read clears a latched ALERT (section 6.1.5).
    ///
    /// # Errors
    /// Returns the first controller error from the pointer write or sample
    /// read. The method discards any partial sample and performs no retries.
    pub fn read_temperature(&self, bus: &mut impl Controller) -> Result<i16, ControllerError> {
        let mut bytes = [0; 2];
        bus.write(self.address, &[0x00])?;
        bus.read(self.address, &mut bytes)?;
        // Byte 2, bit 0 selects the alignment of the signed temperature word.
        let shift = if bytes[1] & 1 == 0 { 4 } else { 3 };
        Ok(i16::from_be_bytes(bytes) >> shift)
    }
}
