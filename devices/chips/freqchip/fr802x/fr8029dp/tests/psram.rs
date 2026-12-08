//! Exercise the public driver with independent memory, a clock and a faultable bus.
#![allow(clippy::unwrap_used)]

use fr8029dp_chip::psram::{Action, Controller, Error, Limit, Psram, Retention, Wake};
use std::{cell::Cell, rc::Rc};

const FULL: Limit = Limit::new(u64::MAX, 10_000);
const BYTES: usize = 0x20_0000;

#[derive(Default)]
struct Signals {
    ticks: Cell<u64>,
    polls: Cell<u32>,
    frozen: Cell<bool>,
    busy: Cell<bool>,
    passing_taps: Cell<u16>,
    tap: Cell<u8>,
    last_probe_tap: Cell<Option<u8>>,
    fail_final_read: Cell<bool>,
    drop_validation_write: Cell<bool>,
    fail_user_write: Cell<bool>,
    slow_user_read: Cell<bool>,
    address_mask: Cell<usize>,
    reset_count: Cell<u32>,
    gated: Cell<bool>,
    refuse_sleep_gate: Cell<bool>,
}

struct Bus {
    signals: Rc<Signals>,
    memory: Vec<u8>,
    pending: u8,
    reset_enabled: bool,
    quad: bool,
    mapped: bool,
    probe_reads: usize,
    read_result: Option<[u8; 4]>,
}

fn fixture() -> (Psram<Bus>, Rc<Signals>) {
    let signals = Rc::new(Signals::default());
    signals.passing_taps.set(0x01f0); // 4 through 8
    signals.address_mask.set(BYTES - 1);
    let bus = Bus {
        signals: Rc::clone(&signals),
        memory: vec![0; BYTES],
        pending: 0,
        reset_enabled: false,
        quad: false,
        mapped: false,
        probe_reads: 0,
        read_result: None,
    };
    (Psram::new(bus), signals)
}

impl Controller for Bus {
    type Error = &'static str;

    fn now(&self) -> u64 {
        self.signals.ticks.get()
    }

    fn idle(&mut self) -> Result<bool, Self::Error> {
        self.signals.polls.update(|n| n + 1);
        if !self.signals.frozen.get() {
            self.signals.ticks.update(|t| t + 1);
        }
        if self.pending != 0 {
            self.pending -= 1;
            return Ok(false);
        }
        Ok(!self.signals.busy.get())
    }

    fn issue(&mut self, action: Action) -> Result<(), Self::Error> {
        match action {
            Action::EnableClock => {
                self.signals.gated.set(false);
                self.mapped = false;
                self.probe_reads = 0;
                self.read_result = None;
            }
            _ if self.pending != 0 || self.signals.gated.get() || self.signals.busy.get() => {
                return Err("controller unavailable");
            }
            Action::PrepareCold => self.quad = false,
            Action::ResetEnable if !self.quad => self.reset_enabled = true,
            Action::Reset if self.reset_enabled => {
                self.reset_enabled = false;
                self.memory.fill(0xdd);
                self.signals.reset_count.update(|n| n + 1);
            }
            Action::EnterQuad => self.quad = true,
            Action::ConfigureAccess if self.quad => self.mapped = true,
            Action::SetReadDelay(tap) if self.mapped && tap < 16 => self.signals.tap.set(tap),
            Action::GateClock => {
                if self.signals.refuse_sleep_gate.get() {
                    return Err("clock still enabled");
                }
                self.signals.gated.set(true);
                self.mapped = false;
                return Ok(());
            }
            _ => return Err("invalid command mode"),
        }
        self.pending = 1;
        Ok(())
    }

    fn begin_read(&mut self, offset: usize, len: usize) -> Result<(), Self::Error> {
        assert!(self.mapped && self.pending == 0 && (1..=4).contains(&len));
        assert!(offset % 4 + len <= 4);
        let offset = offset & self.signals.address_mask.get();
        let mut output = [0; 4];
        output[..len].copy_from_slice(&self.memory[offset..offset + len]);
        if offset == 0 {
            assert_eq!(len, 4);
            self.probe_reads += 1;
            self.signals
                .last_probe_tap
                .set(Some(self.signals.tap.get()));
            if self.signals.passing_taps.get() & (1 << self.signals.tap.get()) == 0
                || (self.probe_reads == 17 && self.signals.fail_final_read.get())
            {
                output[1] ^= 0x80;
            }
        } else {
            assert!(offset >= 4);
        }
        self.read_result = Some(output);
        self.pending = if offset != 0 && self.signals.slow_user_read.get() {
            u8::MAX
        } else {
            1
        };
        Ok(())
    }

    fn read_result(&mut self) -> Result<[u8; 4], Self::Error> {
        assert_eq!(self.pending, 0);
        self.read_result.take().ok_or("missing result")
    }

    fn write(&mut self, offset: usize, input: &[u8]) -> Result<(), Self::Error> {
        assert!(self.mapped && self.pending == 0 && input.len() <= 4);
        assert!(offset % 4 + input.len() <= 4);
        if offset == 0 {
            assert_eq!(input.len(), 4);
            if input != [0x5a; 4] && self.signals.drop_validation_write.get() {
                self.pending = 1;
                return Ok(());
            }
        } else {
            assert!(offset >= 4);
        }
        let offset = offset & self.signals.address_mask.get();
        self.memory[offset..offset + input.len()].copy_from_slice(input);
        self.pending = 1;
        if offset != 0 && self.signals.fail_user_write.get() {
            return Err("write completion unknown");
        }
        Ok(())
    }
}

#[test]
fn retained_wake_recalibrates_only_the_reserved_word_and_keeps_both_sentinels() {
    let (mut ram, bus) = fixture();
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    ram.cold_start(FULL).unwrap();
    assert_eq!(bus.tap.get(), 6);
    ram.buffer(0..4)
        .unwrap()
        .write(0, &[1, 2, 3, 4], FULL)
        .unwrap();
    let last = BYTES - 8..BYTES - 4;
    ram.buffer(last.clone())
        .unwrap()
        .write(0, &[5, 6, 7, 8], FULL)
        .unwrap();
    ram.sleep(FULL).unwrap();
    assert!(bus.gated.get());
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    bus.passing_taps.set(0x8000);
    assert_eq!(ram.wake(Retention::Confirmed, FULL), Ok(Wake::Retained));
    assert_eq!(bus.reset_count.get(), 1);
    assert_eq!(bus.last_probe_tap.get(), Some(15));
    let mut got = [0; 4];
    ram.buffer(0..4).unwrap().read(0, &mut got, FULL).unwrap();
    assert_eq!(got, [1, 2, 3, 4]);
    ram.buffer(last).unwrap().read(0, &mut got, FULL).unwrap();
    assert_eq!(got, [5, 6, 7, 8]);
}

#[test]
fn losing_retention_revokes_access_until_explicit_cold_rebuild() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    ram.sleep(FULL).unwrap();
    assert_eq!(
        ram.wake(Retention::UnknownOrLost, FULL),
        Ok(Wake::ContentsLost)
    );
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    assert_eq!(
        ram.wake(Retention::Confirmed, FULL),
        Err(Error::Unavailable)
    );
    ram.cold_start(FULL).unwrap();
    assert_eq!(bus.reset_count.get(), 2);
    let mut view = ram.buffer(0..1).unwrap();
    view.write(0, &[42], FULL).unwrap();
    let mut byte = [0];
    view.read(0, &mut byte, FULL).unwrap();
    assert_eq!(byte, [42]);
}

#[test]
fn bounds_apply_to_the_physical_capacity_and_every_subrange_without_wrapping() {
    let (mut ram, _) = fixture();
    ram.cold_start(FULL).unwrap();
    for range in [
        0..BYTES - 3,
        usize::MAX..usize::MAX,
        std::ops::Range { start: 8, end: 7 },
    ] {
        assert!(matches!(ram.buffer(range), Err(Error::OutOfBounds)));
    }
    let mut buf = ram.buffer(2..9).unwrap(); // unaligned transfer spanning two words
    buf.write(0, &[1, 2, 3, 4, 5, 6, 7], FULL).unwrap();
    assert_eq!(buf.write(usize::MAX, &[1], FULL), Err(Error::OutOfBounds));
    assert_eq!(buf.read(6, &mut [0; 2], FULL), Err(Error::OutOfBounds));
    assert_eq!(buf.write(7, &[], FULL), Ok(()));
    let mut got = [0; 7];
    buf.read(0, &mut got, FULL).unwrap();
    assert_eq!(got, [1, 2, 3, 4, 5, 6, 7]);
    assert!(ram.buffer(BYTES - 4..BYTES - 4).is_ok());
}

#[test]
fn one_absolute_deadline_covers_multiple_successful_stages_and_all_tap_probes() {
    let (mut ram, bus) = fixture();
    assert_eq!(ram.cold_start(Limit::new(34, 900)), Err(Error::Timeout));
    assert_eq!(bus.ticks.get(), 34);
    assert!(bus.last_probe_tap.get().is_some());
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    ram.cold_start(FULL).unwrap();
}

#[test]
fn frozen_clock_and_permanent_busy_exhaust_the_poll_allowance_on_the_same_instance() {
    let (mut ram, bus) = fixture();
    bus.frozen.set(true);
    bus.busy.set(true);
    assert_eq!(ram.cold_start(Limit::new(100, 9)), Err(Error::Timeout));
    assert_eq!(bus.polls.get(), 9);
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    bus.busy.set(false);
    ram.cold_start(FULL).unwrap();
}

#[test]
fn drain_timeout_does_not_gate_an_active_transfer_or_allow_a_retained_wake() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    bus.busy.set(true);
    let deadline = bus.ticks.get() + 4;
    assert_eq!(ram.sleep(Limit::new(deadline, 30)), Err(Error::Timeout));
    assert_eq!(bus.ticks.get(), deadline);
    assert!(!bus.gated.get());
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    assert_eq!(
        ram.wake(Retention::Confirmed, FULL),
        Err(Error::Unavailable)
    );
    bus.busy.set(false);
    ram.cold_start(FULL).unwrap();
}

#[test]
fn refused_gate_revokes_buffers_until_the_same_owner_cold_starts() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    bus.refuse_sleep_gate.set(true);
    assert_eq!(
        ram.sleep(FULL),
        Err(Error::Controller("clock still enabled"))
    );
    assert!(!bus.gated.get());
    assert_eq!(
        ram.wake(Retention::Confirmed, FULL),
        Err(Error::Unavailable)
    );
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));

    bus.refuse_sleep_gate.set(false);
    ram.cold_start(FULL).unwrap();
    assert_eq!(bus.reset_count.get(), 2);
    ram.sleep(FULL).unwrap();
    assert!(bus.gated.get());
    assert_eq!(ram.wake(Retention::Confirmed, FULL), Ok(Wake::Retained));
}

#[test]
fn lost_or_unstable_calibration_on_wake_never_exposes_the_mapping() {
    for (mask, final_fault) in [(0, false), (0x70, true)] {
        let (mut ram, bus) = fixture();
        ram.cold_start(FULL).unwrap();
        ram.sleep(FULL).unwrap();
        bus.passing_taps.set(mask);
        bus.fail_final_read.set(final_fault);
        assert_eq!(
            ram.wake(Retention::Confirmed, FULL),
            Err(Error::Calibration)
        );
        assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
        bus.passing_taps.set(0xff);
        bus.fail_final_read.set(false);
        ram.cold_start(FULL).unwrap();
    }
}

#[test]
fn retained_wake_detects_a_write_that_did_not_update_the_calibration_word() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    ram.sleep(FULL).unwrap();
    bus.drop_validation_write.set(true);
    assert_eq!(
        ram.wake(Retention::Confirmed, FULL),
        Err(Error::Calibration)
    );
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
}

#[test]
fn uncertain_write_invalidates_even_the_existing_view_until_reinitialized() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    let mut buf = ram.buffer(0..16).unwrap();
    bus.fail_user_write.set(true);
    assert_eq!(
        buf.write(0, &[1; 8], FULL),
        Err(Error::Controller("write completion unknown"))
    );
    bus.fail_user_write.set(false);
    assert_eq!(buf.read(0, &mut [0; 1], FULL), Err(Error::Unavailable));
    assert!(matches!(ram.buffer(2..3), Err(Error::Unavailable)));
    ram.cold_start(FULL).unwrap();
}

#[test]
fn retained_wake_busy_timeout_expires_on_the_deadline_without_access() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    ram.sleep(FULL).unwrap();
    bus.busy.set(true);
    let deadline = bus.ticks.get() + 5;
    assert_eq!(
        ram.wake(Retention::Confirmed, Limit::new(deadline, 100)),
        Err(Error::Timeout)
    );
    assert_eq!(bus.ticks.get(), deadline);
    assert!(matches!(ram.buffer(0..1), Err(Error::Unavailable)));
    bus.busy.set(false);
    ram.cold_start(FULL).unwrap();
}

#[test]
fn payload_transfer_exhausts_one_poll_budget_and_revokes_its_existing_view() {
    let (mut ram, _) = fixture();
    ram.cold_start(FULL).unwrap();
    let mut buf = ram.buffer(0..16).unwrap();
    assert_eq!(
        buf.write(0, &[7; 16], Limit::new(u64::MAX, 4)),
        Err(Error::Timeout)
    );
    assert_eq!(buf.read(0, &mut [0; 4], FULL), Err(Error::Unavailable));
    ram.cold_start(FULL).unwrap();
}

#[test]
fn stalled_read_never_copies_unconfirmed_bytes_to_the_caller() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    bus.slow_user_read.set(true);
    let deadline = bus.ticks.get() + 5;
    let mut view = ram.buffer(0..4).unwrap();
    let mut result = [0xf0; 4];
    assert_eq!(
        view.read(0, &mut result, Limit::new(deadline, 100)),
        Err(Error::Timeout)
    );
    assert_eq!(result, [0xf0; 4]);
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
}

#[test]
fn capacity_probe_distinguishes_two_mebibytes_from_an_aliased_one_mib_device() {
    let (mut ram, bus) = fixture();
    ram.cold_start(FULL).unwrap();
    ram.probe_capacity(FULL).unwrap();
    assert!(ram.buffer(0..4).is_ok());
    bus.address_mask.set(BYTES / 2 - 1);
    assert_eq!(ram.probe_capacity(FULL), Err(Error::ProbeMismatch));
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    bus.address_mask.set(BYTES - 1);
    ram.cold_start(FULL).unwrap();
    ram.probe_capacity(FULL).unwrap();
}
