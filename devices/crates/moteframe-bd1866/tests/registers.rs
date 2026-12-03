// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Host checks of the documented BD1866 transaction shapes using synthetic data.

use moteframe_bd1866::Bd1866;
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

enum Transfer {
    Read {
        register: u8,
        response: &'static [u8],
        result: Result<(), ControllerError>,
    },
    Write {
        frame: &'static [u8],
        result: Result<(), ControllerError>,
    },
}

struct Bus(Option<Transfer>);

impl Controller for Bus {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        let Some(Transfer::Write { frame, result }) = self.0.take() else {
            panic!("unexpected or repeated write");
        };
        assert_eq!(address.get(), 0x40);
        assert_eq!(data, frame);
        result
    }

    fn read(&mut self, _: NormalAddress7, _: &mut [u8]) -> Result<(), ControllerError> {
        panic!("the BD1866 must read with a repeated START");
    }

    fn write_read(
        &mut self,
        address: NormalAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError> {
        let Some(Transfer::Read {
            register,
            response,
            result,
        }) = self.0.take()
        else {
            panic!("unexpected or repeated combined read");
        };
        assert_eq!(address.get(), 0x40);
        assert_eq!(write, [register]);
        assert_eq!(read.len(), response.len());
        if result == Err(ControllerError::IncompleteRead) {
            read[0] = response[0];
        } else if result.is_ok() {
            read.copy_from_slice(response);
        }
        result
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        panic!("the bus owner must choose when to recover");
    }
}

#[test]
fn reads_verbatim_bytes_in_one_combined_transaction() {
    let mut bus = Bus(Some(Transfer::Read {
        register: 0x35,
        response: &[0x00, 0x91, 0xd2],
        result: Ok(()),
    }));
    let mut out = [0xff; 3];
    assert_eq!(
        Bd1866::new().read_register(&mut bus, 0x35, &mut out),
        Ok(())
    );
    assert_eq!(out, [0x00, 0x91, 0xd2]);
}

#[test]
fn discards_partial_bytes_and_propagates_the_first_read_error() {
    let mut bus = Bus(Some(Transfer::Read {
        register: 0x35,
        response: &[0x22, 0x91, 0xd2],
        result: Err(ControllerError::IncompleteRead),
    }));
    let mut out = [0xff; 3];
    assert_eq!(
        Bd1866::new().read_register(&mut bus, 0x35, &mut out),
        Err(ControllerError::IncompleteRead),
    );
    assert_eq!(out, [0; 3]);
}

#[test]
fn rejects_an_empty_receive_buffer_before_bus_io() {
    assert_eq!(
        Bd1866::new().read_register(&mut Bus(None), 0x35, &mut []),
        Err(ControllerError::InvalidLength),
    );
}

#[test]
fn sends_index_and_value_in_one_write() {
    let mut bus = Bus(Some(Transfer::Write {
        frame: &[0x12, 0x8e],
        result: Ok(()),
    }));
    assert_eq!(Bd1866::new().write_register(&mut bus, 0x12, 0x8e), Ok(()));
    assert!(bus.0.is_none());
}

#[test]
fn propagates_write_timeout_without_recovery_or_retry() {
    let mut bus = Bus(Some(Transfer::Write {
        frame: &[0x12, 0x8e],
        result: Err(ControllerError::Timeout),
    }));
    assert_eq!(
        Bd1866::new().write_register(&mut bus, 0x12, 0x8e),
        Err(ControllerError::Timeout),
    );
    assert!(bus.0.is_none());
}

#[test]
fn writes_block_with_one_register_prefix_and_preserves_unused_scratch() {
    let mut bus = Bus(Some(Transfer::Write {
        frame: &[0x12, 0xff, 0x00, 0xa5],
        result: Ok(()),
    }));
    let mut scratch = [0xdd; 5];
    assert_eq!(
        Bd1866::new().write_registers(&mut bus, 0x12, &[0xff, 0, 0xa5], &mut scratch),
        Ok(())
    );
    assert_eq!(scratch, [0x12, 0xff, 0, 0xa5, 0xdd]);
    assert!(bus.0.is_none());
}

#[test]
fn rejects_empty_and_short_scratch_block_without_bus_io() {
    for (bytes, len) in [(&[][..], 3), (&[7, 8], 2)] {
        let mut scratch = [0xdd; 3];
        assert_eq!(
            Bd1866::new().write_registers(&mut Bus(None), 0x12, bytes, &mut scratch[..len]),
            Err(ControllerError::InvalidLength),
        );
        assert_eq!(scratch, [0xdd; 3]);
    }
}

#[test]
fn burst_write_preserves_the_first_data_nack() {
    let mut bus = Bus(Some(Transfer::Write {
        frame: &[0x12, 0xaa, 0x55],
        result: Err(ControllerError::DataNack),
    }));
    assert_eq!(
        Bd1866::new().write_registers(&mut bus, 0x12, &[0xaa, 0x55], &mut [0; 3]),
        Err(ControllerError::DataNack),
    );
    assert!(bus.0.is_none());
}
