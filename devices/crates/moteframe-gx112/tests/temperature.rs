// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Host checks for the temperature register and its two-transfer read sequence.
#![allow(
    clippy::expect_used,
    reason = "The test specifies each expected bus transfer"
)]

use moteframe_gx112::Gx112;
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

struct Bus {
    address: NormalAddress7,
    pointer_write: Option<Result<(), ControllerError>>,
    sample_read: Option<Result<[u8; 2], ControllerError>>,
}

impl Controller for Bus {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        assert_eq!(address, self.address);
        assert_eq!(data, [0x00]);
        self.pointer_write.take().expect("single pointer write")
    }

    fn read(&mut self, address: NormalAddress7, data: &mut [u8]) -> Result<(), ControllerError> {
        assert_eq!(address, self.address);
        assert!(
            self.pointer_write.is_none(),
            "select the temperature register first"
        );
        assert_eq!(data.len(), 2);
        data[0] = 0x55; // A failed controller can still modify the receive buffer.
        data.copy_from_slice(&self.sample_read.take().expect("single sample read")?);
        Ok(())
    }

    fn write_read(
        &mut self,
        _: NormalAddress7,
        _: &[u8],
        _: &mut [u8],
    ) -> Result<(), ControllerError> {
        panic!("datasheet figure 6 shows STOP after selecting the pointer")
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        panic!("driver must propagate the first bus failure")
    }
}

fn measure(
    target: u8,
    select: Result<(), ControllerError>,
    read: Option<Result<[u8; 2], ControllerError>>,
) -> Result<i16, ControllerError> {
    let address = NormalAddress7::new(target).expect("ordinary sensor address");
    let mut bus = Bus {
        address,
        pointer_write: Some(select),
        sample_read: read,
    };
    let result = Gx112::new(address).read_temperature(&mut bus);
    assert!(bus.pointer_write.is_none() && bus.sample_read.is_none());
    result
}

#[test]
fn normal_samples_keep_the_sign_and_sixteenth_degree_resolution() {
    for (bytes, expected) in [
        ([0x19, 0x10], 401), // 25.0625 °C
        ([0xff, 0xf0], -1),  // -0.0625 °C
        ([0xe7, 0x00], -400),
        ([0x00, 0x00], 0),
    ] {
        assert_eq!(measure(0x49, Ok(()), Some(Ok(bytes))), Ok(expected));
    }
}

#[test]
fn extended_samples_use_the_format_bit_in_the_temperature_word() {
    for (bytes, expected) in [
        ([0x4b, 0x01], 2400), // +150 °C
        ([0x0c, 0x89], 401),  // +25.0625 °C
        ([0xff, 0xf9], -1),   // -0.0625 °C
        ([0xe4, 0x81], -880), // -55 °C
    ] {
        assert_eq!(measure(0x4a, Ok(()), Some(Ok(bytes))), Ok(expected));
    }
}

#[test]
fn failed_pointer_selection_returns_the_original_error_before_reading() {
    assert_eq!(
        measure(0x48, Err(ControllerError::AddressNack), None),
        Err(ControllerError::AddressNack)
    );
}

#[test]
fn failed_sample_read_discards_partial_data_and_propagates_the_bus_error() {
    assert_eq!(
        measure(0x4b, Ok(()), Some(Err(ControllerError::IncompleteRead))),
        Err(ControllerError::IncompleteRead)
    );
}
