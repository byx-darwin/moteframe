// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Host tests for the SC7A20 register protocol.

use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};
use moteframe_sc7a20::{Error, Sample, Sc7a20};
use std::collections::VecDeque;

#[derive(Clone, Copy)]
enum Transfer {
    Read(u8, &'static [u8]),
    Write([u8; 2]),
}
use Transfer::{Read, Write};

const COLD_START: [Transfer; 6] = [
    Read(0x0f, &[0x11]),
    Read(0x20, &[0x07]),
    Write([0x23, 0x80]),
    Read(0x23, &[0x80]),
    Write([0x20, 0x37]),
    Read(0x20, &[0x37]),
];

struct Bus {
    address: NormalAddress7,
    script: VecDeque<Transfer>,
    fail_last: Option<ControllerError>,
}

impl Bus {
    fn new(address: u8, script: impl IntoIterator<Item = Transfer>) -> Self {
        let Ok(address) = NormalAddress7::new(address) else {
            panic!("invalid test address");
        };
        Self {
            address,
            script: script.into_iter().collect(),
            fail_last: None,
        }
    }

    fn transfer_result(&self) -> Result<(), ControllerError> {
        if self.script.is_empty()
            && let Some(error) = self.fail_last
        {
            return Err(error);
        }
        Ok(())
    }

    fn finished(&self) {
        assert!(self.script.is_empty(), "missing transfer");
    }
}

impl Controller for Bus {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        assert_eq!(address, self.address);
        let Some(Write(frame)) = self.script.pop_front() else {
            panic!("unexpected write {data:x?}");
        };
        assert_eq!(data, frame);
        self.transfer_result()
    }

    fn write_read(
        &mut self,
        address: NormalAddress7,
        prefix: &[u8],
        out: &mut [u8],
    ) -> Result<(), ControllerError> {
        assert_eq!(address, self.address);
        let Some(Read(pointer, reply)) = self.script.pop_front() else {
            panic!("unexpected write/read {prefix:x?}");
        };
        assert_eq!(prefix, [pointer]);
        // A controller can fill the output buffer and still report a transfer failure.
        out.copy_from_slice(reply);
        self.transfer_result()
    }

    fn read(&mut self, _: NormalAddress7, _: &mut [u8]) -> Result<(), ControllerError> {
        panic!("read without a register pointer")
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        panic!("implicit recovery")
    }
}

#[test]
fn verifies_identity_and_both_control_registers_at_the_board_address() {
    for address in [0x18, 0x19] {
        let mut bus = Bus::new(address, COLD_START);
        let mut device = Sc7a20::new(bus.address);
        assert_eq!(device.start_25hz(&mut bus), Ok(()));
        bus.finished();
    }
}

#[test]
fn rejects_other_id_before_any_configuration_write() {
    let mut bus = Bus::new(0x19, [Read(0x0f, &[0x33])]);
    let mut device = Sc7a20::new(bus.address);
    assert_eq!(device.start_25hz(&mut bus), Err(Error::UnexpectedId(0x33)));
    bus.finished();
}

#[test]
fn refuses_an_active_odr_before_changing_any_register() {
    let mut bus = Bus::new(0x19, [COLD_START[0], Read(0x20, &[0x17])]);
    let mut device = Sc7a20::new(bus.address);
    assert_eq!(
        device.start_25hz(&mut bus),
        Err(Error::NotPoweredDown(0x17))
    );
    bus.finished();
}

#[test]
fn accepts_the_matching_active_mode_by_readback_without_replaying_writes() {
    for (ctrl4, result) in [
        (&[0x80], Ok(())),
        (
            &[0xc0],
            Err(Error::ConfigurationMismatch {
                register: 0x23,
                expected: 0x80,
                actual: 0xc0,
            }),
        ),
    ] {
        let mut bus = Bus::new(
            0x19,
            [COLD_START[0], Read(0x20, &[0x37]), Read(0x23, ctrl4)],
        );
        let mut device = Sc7a20::new(bus.address);
        assert_eq!(device.start_25hz(&mut bus), result);
        bus.finished();
    }
}

#[test]
fn propagates_the_first_bus_failure_at_every_start_phase() {
    for length in 1..=COLD_START.len() {
        let mut bus = Bus::new(0x19, COLD_START.into_iter().take(length));
        bus.fail_last = Some(ControllerError::Timeout);
        let mut device = Sc7a20::new(bus.address);
        assert_eq!(
            device.start_25hz(&mut bus),
            Err(Error::Bus(ControllerError::Timeout))
        );
        assert_eq!(device.read_sample(&mut bus), Err(Error::NotStarted));
        bus.finished();
    }
}

#[test]
fn rejects_wrong_readback_and_stops_at_the_failing_register() {
    for (index, register, expected, actual) in [(3, 0x23, 0x80, &[0x00]), (5, 0x20, 0x37, &[0x3f])]
    {
        let mut bus = Bus::new(
            0x19,
            COLD_START
                .into_iter()
                .take(index)
                .chain([Read(register, actual)]),
        );
        let mut device = Sc7a20::new(bus.address);
        assert_eq!(
            device.start_25hz(&mut bus),
            Err(Error::ConfigurationMismatch {
                register,
                expected,
                actual: actual[0]
            })
        );
        assert_eq!(device.read_sample(&mut bus), Err(Error::NotStarted));
        bus.finished();
    }
}

#[test]
fn reads_all_three_signed_ten_bit_axes_in_one_burst_with_the_status_overrun_flag() {
    let mut bus = Bus::new(
        0x19,
        COLD_START.into_iter().chain([
            Read(0x27, &[0xff]),
            Read(0xa8, &[0x00, 0x80, 0xc0, 0x7f, 0xff, 0xff]),
            Read(0x27, &[0x0f]),
            Read(0xa8, &[0x3f, 0x00, 0x00, 0x40, 0x00, 0xc0]),
        ]),
    );
    let mut device = Sc7a20::new(bus.address);
    assert_eq!(device.start_25hz(&mut bus), Ok(()));
    assert_eq!(
        device.read_sample(&mut bus),
        Ok(Some(Sample {
            x: -512,
            y: 511,
            z: -1,
            overrun: true
        }))
    );
    assert_eq!(
        device.read_sample(&mut bus),
        Ok(Some(Sample {
            x: 0,
            y: 256,
            z: -256,
            overrun: false
        }))
    );
    bus.finished();
}

#[test]
fn skips_the_burst_until_the_status_indicates_complete_xyz() {
    let mut bus = Bus::new(
        0x19,
        COLD_START
            .into_iter()
            .chain([Read(0x27, &[0]), Read(0x27, &[0x87]), Read(0x27, &[0x0b])]),
    );
    let mut device = Sc7a20::new(bus.address);
    assert_eq!(device.read_sample(&mut bus), Err(Error::NotStarted));
    assert_eq!(device.start_25hz(&mut bus), Ok(()));
    for _ in 0..3 {
        assert_eq!(device.read_sample(&mut bus), Ok(None));
    }
    bus.finished();
}

#[test]
fn propagates_status_and_burst_errors_without_returning_a_partial_sample() {
    for length in 1..=2 {
        let mut bus = Bus::new(
            0x19,
            COLD_START.into_iter().chain(
                [Read(0x27, &[0x0f]), Read(0xa8, &[0xff; 6])]
                    .into_iter()
                    .take(length),
            ),
        );
        bus.fail_last = Some(ControllerError::IncompleteRead);
        let mut device = Sc7a20::new(bus.address);
        assert_eq!(device.start_25hz(&mut bus), Ok(()));
        assert_eq!(
            device.read_sample(&mut bus),
            Err(Error::Bus(ControllerError::IncompleteRead))
        );
        bus.finished();
    }
}

#[test]
fn a_failed_second_start_invalidates_previous_configuration() {
    let mut bus = Bus::new(0x19, COLD_START.into_iter().chain([Read(0x0f, &[0])]));
    let mut device = Sc7a20::new(bus.address);
    assert_eq!(device.start_25hz(&mut bus), Ok(()));
    assert_eq!(device.start_25hz(&mut bus), Err(Error::UnexpectedId(0)));
    assert_eq!(device.read_sample(&mut bus), Err(Error::NotStarted));
    bus.finished();
}
