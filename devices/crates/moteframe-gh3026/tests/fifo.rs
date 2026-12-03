// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! FIFO decoding and the synchronous controller contract.

use std::cell::RefCell;
use std::collections::VecDeque;

use embedded_hal::delay::DelayNs;
use moteframe_gh3026::{
    ADDRESS, Error, FifoRead, FifoWord, Gh3026, InterruptError, InterruptStatus, SlotRegisters,
};
use moteframe_i2c::NormalAddress7;
use moteframe_i2c::controller::{Controller, ControllerError};

#[derive(Debug)]
enum Step<'a> {
    Delay,
    Write(&'a [u8], Result<(), ControllerError>),
    Read(&'a [u8], Result<(), ControllerError>),
}

struct Script<'a>(RefCell<VecDeque<Step<'a>>>);

impl<'a> Script<'a> {
    fn new<const N: usize>(steps: [Step<'a>; N]) -> Self {
        Self(RefCell::new(steps.into()))
    }

    fn next(&self) -> Step<'a> {
        let Some(step) = self.0.borrow_mut().pop_front() else {
            panic!("unexpected bus operation");
        };
        step
    }

    fn read_active_slots(&self) -> Result<[Option<SlotRegisters>; 8], ControllerError> {
        let Ok(address) = NormalAddress7::new(ADDRESS) else {
            panic!("GH3026 strap address must be ordinary");
        };
        let result = Gh3026::new(address).read_active_slots(&mut Bus(self), &mut Delay(self));
        assert!(self.0.borrow().is_empty());
        result
    }

    fn acknowledge_interrupt(&self) -> Result<InterruptStatus, InterruptError> {
        let Ok(address) = NormalAddress7::new(ADDRESS) else {
            panic!("GH3026 strap address must be ordinary");
        };
        let result = Gh3026::new(address).acknowledge_interrupt(&mut Bus(self), &mut Delay(self));
        assert!(self.0.borrow().is_empty());
        result
    }

    fn interrupt_status(&self) -> Result<InterruptStatus, ControllerError> {
        let Ok(address) = NormalAddress7::new(ADDRESS) else {
            panic!("GH3026 strap address must be ordinary");
        };
        let result = Gh3026::new(address).interrupt_status(&mut Bus(self), &mut Delay(self));
        assert!(self.0.borrow().is_empty());
        result
    }

    fn read_fifo(&self, output: &mut [FifoWord]) -> Result<FifoRead, Error> {
        let Ok(address) = NormalAddress7::new(ADDRESS) else {
            panic!("GH3026 strap address must be ordinary");
        };
        let mut bus = Bus(self);
        let mut delay = Delay(self);
        let result = Gh3026::new(address).read_fifo(&mut bus, &mut delay, output);
        assert!(self.0.borrow().is_empty());
        result
    }
}

struct Bus<'a, 'b>(&'a Script<'b>);

impl Controller for Bus<'_, '_> {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        assert_eq!(address.get(), 0x14);
        let Step::Write(expected, result) = self.0.next() else {
            panic!("unexpected write or missing preceding STOP-to-START delay");
        };
        assert_eq!(data, expected);
        result
    }

    fn read(&mut self, address: NormalAddress7, data: &mut [u8]) -> Result<(), ControllerError> {
        assert_eq!(address.get(), 0x14);
        let Step::Read(bytes, result) = self.0.next() else {
            panic!("unexpected read or missing preceding STOP-to-START delay");
        };
        if result.is_ok() {
            assert_eq!(data.len(), bytes.len());
        }
        data[..bytes.len()].copy_from_slice(bytes);
        result
    }

    fn write_read(
        &mut self,
        _address: NormalAddress7,
        _write: &[u8],
        _read: &mut [u8],
    ) -> Result<(), ControllerError> {
        panic!("register reads must separate write and read with STOP");
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        panic!("the driver must leave recovery to the bus owner");
    }
}

struct Delay<'a, 'b>(&'a Script<'b>);

impl DelayNs for Delay<'_, '_> {
    fn delay_ns(&mut self, ns: u32) {
        assert!(matches!(self.0.next(), Step::Delay));
        assert!(ns >= 10_000);
    }
}

#[test]
fn decodes_each_header_field_and_unsigned_msb_first_code() {
    let word = FifoWord::from_bytes([0x95, 0x82, 0x34, 0x56]);
    assert_eq!(word.slot, 4);
    assert_eq!(word.adc, 2);
    assert_eq!(word.flags, 5);
    assert_eq!(word.code, 0x0082_3456);
    assert_eq!(FifoWord::from_bytes([0xff; 4]).code, 0x00ff_ffff);
}

#[test]
fn reads_ordered_words_through_stop_delimited_register_transactions() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0x00, 0x02], Ok(())),
        Step::Delay,
        Step::Write(&[0xaa, 0xaa], Ok(())),
        Step::Delay,
        Step::Read(&[0x08, 0x12, 0x34, 0x56, 0x7e, 0x85, 0x43, 0x21], Ok(())),
    ]);
    let mut output = [FifoWord::default(); 3];
    assert_eq!(
        script.read_fifo(&mut output),
        Ok(FifoRead {
            available: 2,
            read: 2,
            more: false,
        })
    );
    assert_eq!(
        output,
        [
            FifoWord {
                slot: 0,
                adc: 1,
                flags: 0,
                code: 0x0012_3456,
            },
            FifoWord {
                slot: 3,
                adc: 3,
                flags: 6,
                code: 0x0085_4321,
            },
            FifoWord::default(),
        ]
    );
}

#[test]
fn limits_a_full_fifo_to_one_bounded_read() {
    let bytes = [0x08, 0x12, 0x34, 0x56].repeat(16);
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0x03, 0x20], Ok(())),
        Step::Delay,
        Step::Write(&[0xaa, 0xaa], Ok(())),
        Step::Delay,
        Step::Read(&bytes, Ok(())),
    ]);
    let mut output = [FifoWord::default(); 24];
    assert_eq!(
        script.read_fifo(&mut output),
        Ok(FifoRead {
            available: 800,
            read: 16,
            more: true,
        })
    );
    assert_eq!(output[15].code, 0x0012_3456);
    assert_eq!(output[16], FifoWord::default());
}

#[test]
fn does_not_consume_more_than_the_caller_can_receive() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0x00, 0x10], Ok(())),
        Step::Delay,
        Step::Write(&[0xaa, 0xaa], Ok(())),
        Step::Delay,
        Step::Read(&[0x08, 0x12, 0x34, 0x56], Ok(())),
    ]);
    let mut output = [FifoWord::default()];
    assert_eq!(
        script.read_fifo(&mut output),
        Ok(FifoRead {
            available: 16,
            read: 1,
            more: true,
        })
    );
}

#[test]
fn reports_empty_fifo_or_empty_output_without_reading_fifo_data() {
    for (count, output_len) in [(0, 1), (1, 0)] {
        let bytes = [0, count];
        let script = Script::new([
            Step::Delay,
            Step::Write(&[0x05, 0x0a], Ok(())),
            Step::Delay,
            Step::Read(&bytes, Ok(())),
        ]);
        let mut output = [FifoWord::default()];
        assert_eq!(
            script.read_fifo(&mut output[..output_len]),
            Ok(FifoRead {
                available: u16::from(count),
                read: 0,
                more: count > 0,
            })
        );
        assert_eq!(output, [FifoWord::default()]);
    }
}

#[test]
fn rejects_out_of_range_count_before_reading_fifo_data() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0x03, 0x21], Ok(())),
    ]);
    let mut output = [FifoWord::default()];
    assert_eq!(
        script.read_fifo(&mut output),
        Err(Error::InvalidFifoCount(801))
    );
    assert_eq!(output, [FifoWord::default()]);
}

#[test]
fn returns_the_first_pointer_write_error_without_retry() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Err(ControllerError::DataNack)),
    ]);
    let mut output = [FifoWord::default()];
    assert_eq!(
        script.read_fifo(&mut output),
        Err(Error::Bus(ControllerError::DataNack))
    );
    assert_eq!(output, [FifoWord::default()]);
}

#[test]
fn does_not_decode_even_complete_words_from_a_failed_fifo_transfer() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0x00, 0x02], Ok(())),
        Step::Delay,
        Step::Write(&[0xaa, 0xaa], Ok(())),
        Step::Delay,
        Step::Read(
            &[0x1c, 0x12, 0x34, 0x56, 0x7e],
            Err(ControllerError::BusStuck),
        ),
    ]);
    let original = FifoWord::from_bytes([0xa0, 0x04, 0x05, 0x06]);
    let mut output = [original; 2];
    assert_eq!(
        script.read_fifo(&mut output),
        Err(Error::Bus(ControllerError::BusStuck))
    );
    assert_eq!(output, [original; 2]);
}

#[test]
fn reads_interrupt_status_without_clearing_observed_flags() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0xc0, 0x60], Ok(())),
    ]);
    let Ok(status) = script.interrupt_status() else {
        panic!("could not read the interrupt status");
    };
    assert_eq!(status.bits(), 0x4060);
    assert!(status.chip_reset());
    assert!(status.fifo_watermark());
    assert!(status.fifo_full());
}

#[test]
fn interrupt_status_returns_the_first_controller_error() {
    let pointer_failure = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Err(ControllerError::DataNack)),
    ]);
    assert_eq!(
        pointer_failure.interrupt_status(),
        Err(ControllerError::DataNack)
    );

    let partial_read = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0x40], Err(ControllerError::IncompleteRead)),
    ]);
    assert_eq!(
        partial_read.interrupt_status(),
        Err(ControllerError::IncompleteRead)
    );
}

#[test]
fn acknowledges_observed_irqs_with_stop_delimited_write_one_to_clear() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0x81, 0x60], Ok(())),
        Step::Delay,
        Step::Write(&[0x05, 0x08, 0x01, 0x60], Ok(())),
    ]);
    let Ok(status) = script.acknowledge_interrupt() else {
        panic!("could not acknowledge the status");
    };
    assert_eq!(status.bits(), 0x0160);
    assert!(status.fifo_watermark());
    assert!(status.fifo_full());
}

#[test]
fn omits_the_acknowledgement_when_there_are_no_supported_irqs() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0x80, 0x00], Ok(())),
    ]);
    let Ok(status) = script.acknowledge_interrupt() else {
        panic!("unexpected status read failure");
    };
    assert_eq!(status.bits(), 0);
    assert!(!status.fifo_watermark() && !status.fifo_full());
}

#[test]
fn short_status_read_does_not_acknowledge_partial_flags() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0x00], Err(ControllerError::IncompleteRead)),
    ]);
    assert_eq!(
        script.acknowledge_interrupt(),
        Err(InterruptError::Read(ControllerError::IncompleteRead)),
    );
}

#[test]
fn uncertain_acknowledgement_returns_the_status_and_the_first_error() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x05, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0x00, 0x40], Ok(())),
        Step::Delay,
        Step::Write(&[0x05, 0x08, 0x00, 0x40], Err(ControllerError::BusStuck)),
    ]);
    let Err(InterruptError::Acknowledge { status, error }) = script.acknowledge_interrupt() else {
        panic!("unexpected acknowledgement result");
    };
    assert_eq!(error, ControllerError::BusStuck);
    assert_eq!(status.bits(), 0x0040);
    assert!(status.fifo_full() && !status.fifo_watermark());
}

#[test]
fn reads_enabled_slot_blocks_in_order_as_register_words() {
    let first = [
        0, 0x48, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 4, 0,
    ];
    let last = [
        0, 0x44, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 2, 3,
    ];
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x01, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0, 0x81], Ok(())),
        Step::Delay,
        Step::Write(&[0x01, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&first, Ok(())),
        Step::Delay,
        Step::Write(&[0x01, 0xce], Ok(())),
        Step::Delay,
        Step::Read(&last, Ok(())),
    ]);
    let mut expected = [None; 8];
    expected[0] = Some(SlotRegisters {
        control: 0x0048,
        pd_map: 0x0400,
        background: 0,
        drives: [0x0302, 0x0400],
    });
    expected[7] = Some(SlotRegisters {
        control: 0x0044,
        pd_map: 0x0004,
        background: 0,
        drives: [0x0400, 0x0203],
    });
    assert_eq!(script.read_active_slots(), Ok(expected));
}

#[test]
fn partial_slot_read_returns_the_first_failure_without_reading_another_slot() {
    let script = Script::new([
        Step::Delay,
        Step::Write(&[0x01, 0x08], Ok(())),
        Step::Delay,
        Step::Read(&[0, 0x81], Ok(())),
        Step::Delay,
        Step::Write(&[0x01, 0x0a], Ok(())),
        Step::Delay,
        Step::Read(&[0, 0x48], Err(ControllerError::IncompleteRead)),
    ]);
    assert_eq!(
        script.read_active_slots(),
        Err(ControllerError::IncompleteRead)
    );
}
