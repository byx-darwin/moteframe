//! Host model for cooperative, single-owner I²C0 transactions.
#![cfg(feature = "i2c-step")]

use mh1902t_chip::{
    Pad, PinPlan, Route,
    peripherals::{
        Access, Clocks, Register as R, Registers,
        i2c::{
            NormalAddress7,
            step::{Bus, Cause, ControllerError as E, Failure, Step, Transfer},
        },
    },
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const GATE: u32 = 0x4001_f004;
const RESET: u32 = 0x4001_f00c;
const MUX: u32 = 0x4001_d184;
const LINES: u32 = 0x4001_d010;
const TARGET: u32 = 0x4001_1004;
const DATA: u32 = 0x4001_1010;
const RAW: u32 = 0x4001_1034;
const CLEAR: u32 = 0x4001_1040;
const ENABLE: u32 = 0x4001_106c;
const STATUS: u32 = 0x4001_1070;
const ABORT: u32 = 0x4001_1080;
const ENABLED: u32 = 0x4001_109c;
const STOP: u32 = 0x200;

#[derive(Default)]
struct Model {
    values: BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    accesses: usize,
    data_accesses: usize,
    incoming: u8,
    after_status: Option<(u32, u32)>,
    ignore: Option<u32>,
    hold_enable: bool,
}

#[derive(Clone, Default)]
struct Mock(Rc<RefCell<Model>>);
impl Mock {
    fn get(&self, addr: u32) -> u32 {
        self.0
            .borrow()
            .values
            .get(&addr)
            .copied()
            .unwrap_or_default()
    }
    fn set(&self, addr: u32, value: u32) {
        self.0.borrow_mut().values.insert(addr, value);
    }
    fn writes(&self, addr: u32) -> Vec<u32> {
        self.0
            .borrow()
            .writes
            .iter()
            .filter_map(|&(a, v)| (a == addr).then_some(v))
            .collect()
    }
    fn count(&self) -> usize {
        self.0.borrow().accesses
    }
}
impl Registers for Mock {
    fn read(&mut self, r: R) -> u32 {
        assert_eq!(r.access(), Access::Word);
        let a = r.address();
        self.0.borrow_mut().accesses += 1;
        if a == DATA {
            self.0.borrow_mut().data_accesses += 1;
        }
        let before = self.get(a);
        match a {
            STATUS => {
                let next = self.0.borrow_mut().after_status.take();
                if let Some((raw, status)) = next {
                    self.set(RAW, raw);
                    self.set(STATUS, status);
                }
            }
            DATA => {
                assert_ne!(self.get(STATUS) & 8, 0);
                self.set(STATUS, self.get(STATUS) & !8);
                let mut m = self.0.borrow_mut();
                m.incoming = m.incoming.wrapping_add(1);
                return u32::from(m.incoming);
            }
            CLEAR => self.set(RAW, 0),
            _ => {}
        }
        before
    }
    fn write(&mut self, r: R, v: u32) {
        assert_eq!(r.access(), Access::Word);
        let a = r.address();
        self.0.borrow_mut().accesses += 1;
        if a == DATA {
            self.0.borrow_mut().data_accesses += 1;
        }
        self.0.borrow_mut().writes.push((a, v));
        if self.0.borrow().ignore == Some(a) {
            return;
        }
        self.set(a, v);
        match a {
            ENABLE if !self.0.borrow().hold_enable => self.set(ENABLED, v & 1),
            RESET => {
                assert_eq!(v, 1 << 18);
                assert_eq!(self.get(ENABLED), 0);
                self.set(RAW, 0);
                self.set(STATUS, 6);
            }
            DATA => {
                assert_eq!(self.get(ENABLED), 1);
                assert_eq!(self.get(STATUS) & 0xa, 2);
                self.set(STATUS, if v & STOP == 0 { 0x27 } else { 6 });
                if v & 0x100 != 0 {
                    self.set(STATUS, self.get(STATUS) | 8);
                }
                if v & STOP != 0 {
                    self.set(RAW, self.get(RAW) | STOP);
                }
            }
            _ => {}
        }
    }
}

fn ok<T, U: std::fmt::Debug>(v: Result<T, U>) -> T {
    v.unwrap_or_else(|e| panic!("{e:?}"))
}
fn addr(n: u8) -> NormalAddress7 {
    ok(NormalAddress7::new(n))
}
fn setup() -> (Mock, Clocks) {
    let mut io = Mock::default();
    io.0.borrow_mut().values.extend([
        (0x4001_f02c, 120_000),
        (0x4001_f030, 60_000),
        (GATE, 0x88),
        (MUX, 0x1234_5670),
        (LINES, 0x3_0000),
        (STATUS, 6),
    ]);
    let clocks = ok(Clocks::read(&mut io));
    (io, clocks)
}

fn poll(op: &mut Transfer<'_, '_, Mock>, io: &Mock, now: u32) -> Step {
    let before = io.count();
    let bytes = io.0.borrow().data_accesses;
    let result = op.step(now);
    assert!(io.count() - before <= 32, "excess per-step MMIO");
    assert!(io.0.borrow().data_accesses - bytes <= 1);
    result
}
fn finish(mut op: Transfer<'_, '_, Mock>, io: &Mock, now: u32) -> Result<(), Failure> {
    for i in 0..1600 {
        if let Step::Done(result) = poll(&mut op, io, now.wrapping_add(i)) {
            let n = io.count();
            op.cancel();
            assert_eq!(op.step(now), Step::Retired);
            assert_eq!(io.count(), n);
            return result;
        }
    }
    panic!("operation not bounded");
}
fn ready(io: &mut Mock, c: Clocks) -> Bus<'_, Mock> {
    let tap = io.clone();
    let mut bus = ok(Bus::claim(&mut PinPlan::default(), io, c));
    ok(finish(ok(bus.recover(0, 32)), &tap, 0));
    assert!(bus.ready());
    bus
}
fn submitted(op: &mut Transfer<'_, '_, Mock>, io: &Mock) {
    let count = io.writes(DATA).len();
    for _ in 0..16 {
        assert_eq!(poll(op, io, 0), Step::Pending);
        if io.writes(DATA).len() > count {
            return;
        }
    }
    panic!("command missing");
}

#[test]
fn step_i2c_two_targets_stagger_after_stop_and_disable() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut rx = [0; 2];
    ok(finish(
        ok(bus.start(addr(0x31), &[7, 8], &mut rx, 0, 32)),
        &tap,
        0,
    ));
    assert_eq!(rx, [1, 2]);
    assert_eq!(tap.writes(DATA), [7, 8, 0x500, 0x300]);
    assert!(bus.ready());
    assert_eq!(tap.get(ENABLED), 0);
    // No transfer is held across this device's conversion delay.
    ok(finish(
        ok(bus.start(addr(0x54), &[9], &mut [], 70, 32)),
        &tap,
        70,
    ));
    ok(finish(
        ok(bus.start(addr(0x31), &[], &mut rx, 120, 32)),
        &tap,
        120,
    ));
    assert_eq!(rx, [3, 4]);
    assert_eq!(tap.writes(TARGET), [0x31, 0x54, 0x31]);
    assert_eq!(tap.writes(DATA), [7, 8, 0x500, 0x300, 0x209, 0x100, 0x300]);
    assert_eq!(tap.writes(ENABLE).iter().filter(|&&v| v == 1).count(), 3);
    assert_eq!(tap.get(GATE), 0x14_0088);
    assert_eq!(tap.get(MUX), 0x1234_5670);
    assert_eq!(tap.get(0x4001_1014), 297);
    assert_eq!(tap.get(0x4001_1018), 300);
}

#[test]
fn step_i2c_conflict_and_invalid_requests_do_no_io() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut plan = PinPlan::default();
    ok(plan.reserve_pad(Pad::Pb1));
    assert!(Bus::claim(&mut plan, &mut io, c).is_err());
    ok(plan.reserve_pad(Pad::Pb0));
    let mut plan = PinPlan::default();
    ok(plan.reserve(Route::Jtag));
    let mut bus = ok(Bus::claim(&mut plan, &mut io, c));
    assert!(plan.reserve(Route::I2c0).is_err());
    assert_eq!(tap.count(), 4);
    assert_eq!(
        bus.start(addr(0x20), &[1], &mut [], 0, 8).err(),
        Some(E::RecoveryRequired)
    );
    for t in [0, 1 << 31, u32::MAX] {
        assert_eq!(bus.recover(0, t).err(), Some(E::Timeout));
    }
    assert_eq!(tap.count(), 4);
    ok(finish(ok(bus.recover(0, 32)), &tap, 0));
    let n = tap.count();
    for (tx, rx) in [(0, 0), (256, 0), (1, 256)] {
        assert_eq!(
            bus.start(addr(0x20), &[1; 256][..tx], &mut [0; 256][..rx], 0, 40)
                .err(),
            Some(E::InvalidLength)
        );
    }
    assert_eq!(
        bus.start(addr(0x20), &[7], &mut [], 0, 0).err(),
        Some(E::Timeout)
    );
    assert!(bus.ready());
    assert_eq!(tap.count(), n);
}
fn failed(cause: Cause, cleanup: Result<(), E>) -> Result<(), Failure> {
    Err(Failure { cause, cleanup })
}
fn blocked(bus: &mut Bus<'_, Mock>, io: &Mock) {
    let n = io.count();
    assert!(!bus.ready());
    assert_eq!(
        bus.start(addr(0x29), &[7], &mut [], 1, 32).err(),
        Some(E::RecoveryRequired)
    );
    assert_eq!(io.count(), n);
}

#[test]
fn step_i2c_maximum_buffers_remain_bounded_and_private() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut rx = [0; 255];
    let op = ok(bus.start(addr(0x3b), &[0xdb; 255], &mut rx, 0, 1024));
    assert_eq!(format!("{op:?}"), "Transfer { stage: Target, .. }");
    ok(finish(op, &tap, 0));
    assert_eq!(rx, core::array::from_fn(|i| ok(u8::try_from(i + 1))));
    let tx = tap.writes(DATA);
    assert_eq!(tx.len(), 510);
    assert_eq!(tx[..255], [0xdb; 255]);
    assert_eq!(tx[255], 0x500);
    assert_eq!(tx[256..509], [0x100; 253]);
    assert_eq!(tx[509], 0x300);
}

#[test]
fn step_i2c_enable_tx_capacity_and_rx_data_yield() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut rx = [0; 1];
    tap.0.borrow_mut().hold_enable = true;
    let mut op = ok(bus.start(addr(0x32), &[9], &mut rx, 0, 32));
    for i in 0..4 {
        assert_eq!(poll(&mut op, &tap, i), Step::Pending);
    }
    assert_eq!(tap.writes(DATA), []);
    tap.0.borrow_mut().hold_enable = false;
    tap.set(ENABLED, 1);
    tap.set(STATUS, 4);
    assert_eq!(poll(&mut op, &tap, 4), Step::Pending);
    assert_eq!(tap.writes(DATA), []);
    tap.set(STATUS, 6);
    assert_eq!(poll(&mut op, &tap, 5), Step::Pending);
    assert_eq!(tap.writes(DATA), [9]);
    tap.set(STATUS, 1);
    assert_eq!(poll(&mut op, &tap, 6), Step::Pending);
    assert_eq!(tap.writes(DATA), [9]);
    tap.set(STATUS, 3);
    assert_eq!(poll(&mut op, &tap, 7), Step::Pending);
    tap.set(STATUS, 7);
    tap.set(RAW, 0);
    for i in 8..12 {
        assert_eq!(poll(&mut op, &tap, i), Step::Pending);
    }
    assert_eq!(tap.writes(DATA), [9, 0x700]);
    tap.set(STATUS, 14);
    tap.set(RAW, STOP);
    ok(finish(op, &tap, 12));
    assert_eq!(rx, [1]);
}

#[test]
fn step_i2c_disable_and_both_lines_must_follow_idle_stop() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut op = ok(bus.start(addr(0x27), &[9], &mut [], 0, 50));
    submitted(&mut op, &tap);
    tap.set(RAW, 0);
    assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
    tap.set(RAW, STOP);
    for s in [7, 2, 14, 0x26, 0x46] {
        tap.set(STATUS, s);
        assert_eq!(poll(&mut op, &tap, 2), Step::Pending);
        assert_eq!(tap.get(ENABLE), 1);
    }
    tap.set(STATUS, 6);
    tap.0.borrow_mut().hold_enable = true;
    for _ in 0..3 {
        assert_eq!(poll(&mut op, &tap, 3), Step::Pending);
    }
    assert_eq!(tap.writes(ENABLE), [0, 1, 0]);
    tap.set(ENABLED, 0);
    for line in [0, 0x1_0000, 0x2_0000] {
        tap.set(LINES, line);
        assert_eq!(poll(&mut op, &tap, 4), Step::Pending);
    }
    tap.set(LINES, 0x3_0000);
    ok(finish(op, &tap, 5));
    assert!(bus.ready());
}

#[test]
fn step_i2c_late_stop_resamples_last_rx_without_reissuing() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut rx = [0; 1];
    let mut op = ok(bus.start(addr(0x27), &[], &mut rx, 0, 32));
    submitted(&mut op, &tap);
    tap.set(STATUS, 6);
    tap.set(RAW, 0);
    tap.0.borrow_mut().after_status = Some((STOP, 14));
    assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
    ok(finish(op, &tap, 2));
    assert_eq!(tap.writes(DATA), [0x300]);
    assert_eq!(rx, [1]);
}

#[test]
fn step_i2c_early_stop_or_missing_last_byte_never_completes() {
    for n in 0..=2 {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut rx = vec![0xaa; n];
        let prefix: &[u8] = if n == 0 { &[2, 3] } else { &[] };
        let mut op = ok(bus.start(addr(0x27), prefix, &mut rx, 0, 12));
        submitted(&mut op, &tap);
        tap.set(RAW, STOP);
        tap.set(STATUS, 6);
        assert_eq!(
            finish(op, &tap, 1),
            failed(Cause::Controller(E::IncompleteRead), Ok(()))
        );
        assert_eq!(tap.writes(DATA).len(), 1);
        assert_eq!(rx, vec![0xaa; n]);
        blocked(&mut bus, &tap);
    }
}

#[test]
fn step_i2c_abort_causes_and_fifo_faults_outrank_stop() {
    for (raw, why, error) in [
        (0x40, 1, E::AddressNack),
        (0x40, 8, E::DataNack),
        (0x40, 0x1001, E::ArbitrationLost),
        (0x40, 0x800, E::BusStuck),
        (1, 0, E::BusStuck),
        (2, 0, E::BusStuck),
        (8, 0, E::BusStuck),
    ] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut op = ok(bus.start(addr(0x27), &[0xcd], &mut [], 0, 32));
        submitted(&mut op, &tap);
        tap.set(ABORT, why);
        tap.0.borrow_mut().after_status = Some((STOP | raw, 6));
        assert_eq!(
            finish(op, &tap, 1),
            failed(Cause::Controller(error), Ok(()))
        );
        blocked(&mut bus, &tap);
        ok(finish(ok(bus.recover(60, 16)), &tap, 60));
        assert_eq!(tap.writes(DATA), [0x2cd]);
        assert!(bus.ready());
    }
}

#[test]
fn step_i2c_first_error_survives_cancel_and_stuck_disable() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut op = ok(bus.start(addr(0x27), &[0xcd, 4], &mut [], 0, 8));
    submitted(&mut op, &tap);
    tap.set(RAW, 0x40);
    tap.set(ABORT, 8);
    tap.0.borrow_mut().hold_enable = true;
    assert_eq!(poll(&mut op, &tap, 7), Step::Pending);
    op.cancel();
    assert_eq!(poll(&mut op, &tap, 14), Step::Pending);
    assert_eq!(
        finish(op, &tap, 15),
        failed(Cause::Controller(E::DataNack), Err(E::Timeout))
    );
    assert_eq!(tap.writes(ENABLE), [0, 1, 0]);
    blocked(&mut bus, &tap);
    assert_eq!(
        finish(ok(bus.recover(20, 4)), &tap, 20),
        failed(Cause::Controller(E::Timeout), Err(E::Timeout))
    );
    assert_eq!(tap.writes(RESET).len(), 1);
    tap.0.borrow_mut().hold_enable = false;
    tap.set(STATUS, 6); // The aborted master has finally gone idle.
    ok(finish(ok(bus.recover(40, 16)), &tap, 40));
    assert_eq!(tap.writes(DATA), [0xcd]);
}

#[test]
fn step_i2c_cancellation_wins_deadline_and_blocks_late_success() {
    for stage in 0..=3 {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut op = ok(bus.start(addr(0x27), &[9], &mut [], 0, 8));
        for i in 0..stage {
            assert_eq!(poll(&mut op, &tap, i), Step::Pending);
        }
        let n = tap.count();
        op.cancel();
        op.cancel();
        assert_eq!(tap.count(), n);
        assert_eq!(finish(op, &tap, 8), failed(Cause::Cancelled, Ok(())));
        assert_eq!(tap.writes(DATA).len(), usize::from(stage >= 2));
        blocked(&mut bus, &tap);
        tap.set(RAW, STOP);
        ok(finish(ok(bus.recover(10, 16)), &tap, 10));
        ok(finish(
            ok(bus.start(addr(0x47), &[1], &mut [], 32, 16)),
            &tap,
            32,
        ));
        assert!(bus.ready());
        assert_eq!(tap.writes(DATA).last(), Some(&0x201));
    }
}

#[test]
fn step_i2c_timeout_wrap_and_missing_stop_never_replay_a_write() {
    for (tick, success) in [(3, true), (4, false), (5, false)] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut op = ok(bus.start(addr(0x27), &[9], &mut [], u32::MAX - 3, 8));
        submitted(&mut op, &tap);
        tap.set(RAW, 0);
        assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
        tap.set(RAW, STOP);
        assert_eq!(poll(&mut op, &tap, 2), Step::Pending);
        let result = finish(op, &tap, tick);
        if success {
            ok(result);
            assert!(bus.ready());
        } else {
            assert_eq!(result, failed(Cause::Controller(E::Timeout), Ok(())));
            blocked(&mut bus, &tap);
        }
        assert_eq!(tap.writes(DATA), [0x209]);
    }
}

#[test]
fn step_i2c_frozen_clock_still_exits_both_windows() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut op = ok(bus.start(addr(0x27), &[9], &mut [], 0, 1000));
    for i in 1..=8192 {
        let result = poll(&mut op, &tap, 0);
        if i == 2 {
            assert_eq!(tap.writes(DATA), [0x209]);
            tap.set(RAW, 0);
            tap.set(LINES, 0);
        }
        if i == 4096 {
            assert_eq!(tap.get(ENABLE), 1);
        }
        if i == 4097 {
            assert_eq!(tap.get(ENABLE), 0);
        }
        if i < 8192 {
            assert_eq!(result, Step::Pending);
        } else {
            assert_eq!(
                result,
                Step::Done(failed(Cause::Controller(E::Timeout), Err(E::Timeout)))
            );
        }
    }
    assert_eq!(tap.writes(DATA), [0x209]);
}

#[test]
fn step_i2c_abandoned_receive_keeps_reservation_until_recovery() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut first = [0xaa];
    {
        let mut op = ok(bus.start(addr(0x27), &[], &mut first, 0, 16));
        submitted(&mut op, &tap);
        // End the borrow without polling to completion. No DMA retains the reference.
    }
    blocked(&mut bus, &tap);
    tap.set(STATUS, 0x2e);
    assert!(finish(ok(bus.recover(10, 4)), &tap, 10).is_err());
    assert_eq!(tap.writes(RESET).len(), 1);
    blocked(&mut bus, &tap);
    tap.set(STATUS, 14);
    ok(finish(ok(bus.recover(32, 16)), &tap, 32));
    let mut second = [0; 1];
    ok(finish(
        ok(bus.start(addr(0x30), &[], &mut second, 64, 16)),
        &tap,
        64,
    ));
    assert_eq!(first, [0xaa]);
    assert_eq!(second, [1]);
    assert_eq!(tap.writes(DATA), [0x300, 0x300]);
}

#[test]
fn step_i2c_stuck_lines_forbid_handoff_and_recovery() {
    for lines in [1 << 16, 2 << 16] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut op = ok(bus.start(addr(0x27), &[9], &mut [], 0, 8));
        submitted(&mut op, &tap);
        tap.set(LINES, lines);
        assert_eq!(
            finish(op, &tap, 1),
            failed(Cause::Controller(E::Timeout), Err(E::Timeout))
        );
        blocked(&mut bus, &tap);
        assert!(finish(ok(bus.recover(30, 8)), &tap, 30).is_err());
        blocked(&mut bus, &tap);
        assert_eq!(tap.writes(LINES), []);
        assert_eq!(tap.writes(MUX), []);
        tap.set(LINES, 0x3_0000);
        ok(finish(ok(bus.recover(50, 12)), &tap, 50));
    }
}

#[test]
fn step_i2c_setup_readback_and_target_failure_block_commands() {
    for addr in [
        GATE,
        0x4001_1030,
        0x4001_10a0,
        0x4001_1014,
        0x4001_1018,
        0x4001_107c,
        0x4001_1000,
    ] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ok(Bus::claim(&mut PinPlan::default(), &mut io, c));
        tap.set(addr, 0x80);
        tap.0.borrow_mut().ignore = Some(addr);
        let result = finish(ok(bus.recover(0, 16)), &tap, 0);
        assert_eq!(
            result.err().map(|f| f.cause),
            Some(Cause::Controller(E::BusStuck))
        );
        blocked(&mut bus, &tap);
        assert_eq!(tap.writes(addr).len(), 1);
    }
    for bad in [TARGET, ENABLE] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        tap.0.borrow_mut().ignore = Some(bad);
        let result = finish(ok(bus.start(addr(0x21), &[2], &mut [], 0, 16)), &tap, 0);
        assert_eq!(result, failed(Cause::Controller(E::BusStuck), Ok(())));
        assert_eq!(tap.writes(DATA), []);
        blocked(&mut bus, &tap);
    }
}

#[test]
fn step_i2c_gate_or_mux_loss_never_steals_a_pin() {
    for (a, v) in [(GATE, 1 << 20), (GATE, 1 << 18), (MUX, 1), (MUX, 4)] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        let mut op = ok(bus.start(addr(0x27), &[9, 10], &mut [], 0, 8));
        submitted(&mut op, &tap);
        tap.set(a, v);
        assert_eq!(
            finish(op, &tap, 1),
            failed(Cause::Controller(E::BusStuck), Err(E::BusStuck))
        );
        assert_eq!(tap.writes(DATA), [9]);
        assert_eq!(tap.writes(MUX), []);
        blocked(&mut bus, &tap);
        if a == MUX {
            assert!(finish(ok(bus.recover(20, 16)), &tap, 20).is_err());
        }
        tap.set(MUX, 0);
        tap.set(STATUS, 6); // Board has restored the route and cleared activity.
        ok(finish(ok(bus.recover(50, 16)), &tap, 50));
    }
}
#[test]
fn step_i2c_first_command_rechecks_idle_and_lines_after_backpressure() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut op = ok(bus.start(addr(0x35), &[4], &mut [], 0, 16));
    assert_eq!(poll(&mut op, &tap, 0), Step::Pending);
    tap.set(STATUS, 4);
    assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
    tap.set(STATUS, 7);
    tap.set(LINES, 0x1_0000);
    assert_eq!(poll(&mut op, &tap, 2), Step::Pending);
    assert_eq!(tap.writes(DATA), []);
    tap.set(STATUS, 6);
    assert_eq!(poll(&mut op, &tap, 3), Step::Pending);
    assert_eq!(tap.writes(DATA), []);
    tap.set(LINES, 0x3_0000);
    ok(finish(op, &tap, 4));
}

#[test]
fn step_i2c_partial_rx_cancel_preserves_unread_bytes() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut rx = [0xaa; 2];
    let mut op = ok(bus.start(addr(0x24), &[], &mut rx, 0, 16));
    submitted(&mut op, &tap);
    assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
    assert_eq!(poll(&mut op, &tap, 2), Step::Pending);
    op.cancel();
    assert_eq!(poll(&mut op, &tap, 3), Step::Pending);
    tap.set(STATUS, 6);
    assert_eq!(finish(op, &tap, 4), failed(Cause::Cancelled, Ok(())));
    assert_eq!(rx, [1, 0xaa]);
    blocked(&mut bus, &tap);
    assert_eq!(tap.writes(DATA), [0x100, 0x300]);
}

#[test]
fn step_i2c_late_abort_during_release_is_not_success() {
    let (mut io, c) = setup();
    let tap = io.clone();
    let mut bus = ready(&mut io, c);
    let mut op = ok(bus.start(addr(0x24), &[1], &mut [], 0, 16));
    submitted(&mut op, &tap);
    assert_eq!(poll(&mut op, &tap, 1), Step::Pending);
    assert_eq!(tap.get(ENABLE), 0);
    tap.set(ABORT, 1);
    tap.0.borrow_mut().after_status = Some((0x40, 6));
    assert_eq!(
        finish(op, &tap, 2),
        failed(Cause::Controller(E::AddressNack), Ok(()))
    );
    assert_eq!(tap.writes(ENABLE), [0, 1, 0]);
    blocked(&mut bus, &tap);
}

#[test]
fn step_i2c_configuration_drift_blocks_next_target() {
    for reg in [
        0x4001_1000,
        0x4001_1014,
        0x4001_1018,
        0x4001_1030,
        0x4001_107c,
        0x4001_10a0,
    ] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        tap.set(reg, 0x80);
        assert_eq!(
            finish(ok(bus.start(addr(0x24), &[1], &mut [], 0, 16)), &tap, 0),
            failed(Cause::Controller(E::BusStuck), Ok(()))
        );
        assert_eq!(tap.writes(TARGET), []);
        assert_eq!(tap.writes(DATA), []);
        blocked(&mut bus, &tap);
    }
}
#[test]
fn step_i2c_lost_prefix_never_submits_tail_as_new_transaction() {
    for read in [true, false] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ready(&mut io, c);
        tap.0.borrow_mut().ignore = Some(DATA);
        let mut rx = vec![0u8; usize::from(read)];
        let tx: &[u8] = if read { &[0x12] } else { &[0x12, 0x34] };
        let mut op = ok(bus.start(addr(0x28), tx, &mut rx, 0, 12));
        submitted(&mut op, &tap);
        tap.0.borrow_mut().ignore = None;
        assert_eq!(
            finish(op, &tap, 1),
            failed(Cause::Controller(E::Timeout), Ok(()))
        );
        assert_eq!(tap.writes(DATA), [0x12]);
        blocked(&mut bus, &tap);
    }
}
#[test]
fn step_i2c_recovery_rejects_late_abort_or_stale_stop() {
    for (flags, error) in [(0x40, E::DataNack), (STOP, E::BusStuck)] {
        let (mut io, c) = setup();
        let tap = io.clone();
        let mut bus = ok(Bus::claim(&mut PinPlan::default(), &mut io, c));
        let mut op = ok(bus.recover(0, 12));
        for i in 0..3 {
            assert_eq!(poll(&mut op, &tap, i), Step::Pending);
        }
        tap.set(ABORT, 8);
        tap.0.borrow_mut().after_status = Some((flags, 6));
        assert_eq!(
            finish(op, &tap, 3),
            failed(Cause::Controller(error), Ok(()))
        );
        blocked(&mut bus, &tap);
    }
}
