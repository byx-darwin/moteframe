//! TIMM0 channel 2 ownership, isolation and update traces.
#![cfg(feature = "pwm")]
use mh1902t_chip::{
    Conflict, Pad, PinPlan, Route,
    peripherals::{
        Access, Clocks, Error, Register, Registers,
        pwm::{Pwm2, Pwm2State},
    },
};
use std::collections::BTreeMap;

const LOW: u32 = 0x4001_3028;
const CTRL: u32 = 0x4001_3030;
const HIGH: u32 = 0x4001_30b8;
const DATA: u32 = 0x4001_d000;
const SET: u32 = 0x4001_d004;
const DIR: u32 = 0x4001_d008;
const PULL: u32 = 0x4001_d00c;
const ALT: u32 = 0x4001_d180;
const ALT_B: u32 = 0x4001_d184;
const GATE: u32 = 0x4001_f004;
const GPIO: u32 = 1 << 20;
const TIMER: u32 = 1 << 21;
const NEIGHBORS: u32 = 0x00ff_ffcf;

#[derive(Default)]
struct Bus {
    mem: BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    drop_write: Option<(u32, u32)>,
    corrupt_route: bool,
}

impl Bus {
    fn value(&self, addr: u32) -> u32 {
        self.mem.get(&addr).copied().unwrap_or(0)
    }

    fn isolated(&self) -> bool {
        self.value(ALT) & 0x30 == 0x10
            && (self.value(DATA) | self.value(DIR) | self.value(PULL)) & 4 == 0
    }
}

impl Registers for Bus {
    fn read(&mut self, r: Register) -> u32 {
        assert_eq!(r.access(), Access::Word);
        let address = r.address();
        match address {
            LOW | HIGH | CTRL => assert_ne!(self.value(GATE) & TIMER, 0),
            ALT | ALT_B | DIR | PULL | DATA => assert_ne!(self.value(GATE) & GPIO, 0),
            GATE | 0x4001_f02c | 0x4001_f030 => {}
            _ => panic!("unexpected read {address:x}"),
        }
        self.value(address)
    }

    fn write(&mut self, r: Register, value: u32) {
        assert_eq!(r.access(), Access::Word);
        let addr = r.address();
        let changed = self.value(addr) ^ value;
        match addr {
            GATE => assert_eq!(changed & !(GPIO | TIMER), 0),
            SET => assert_eq!(value, 4 << 16),
            ALT => assert_eq!(changed & !0x30, 0),
            DIR | PULL => assert_eq!(changed & !4, 0),
            LOW | HIGH => {
                assert!(self.isolated());
                assert_eq!(self.value(CTRL), 14);
            }
            // A pending raw IRQ must stay masked even on rollback.
            CTRL => assert!(matches!(value, 4 | 14 | 15)),
            _ => panic!("unexpected write {addr:x}"),
        }
        self.writes.push((addr, value));
        if self.drop_write == Some((addr, value)) {
            return;
        }
        if self.corrupt_route && addr == ALT && value & 0x30 == 0x20 {
            self.mem.insert(ALT, value | 0x30);
        } else if addr == SET {
            self.mem.insert(DATA, self.value(DATA) & !4);
        } else {
            self.mem.insert(addr, value);
        }
    }
}

fn setup() -> (Bus, Clocks, Pwm2) {
    let mut bus = Bus::default();
    bus.mem.extend([
        (0x4001_f02c, 120_000),
        (0x4001_f030, 60_000),
        (GATE, TIMER | GPIO | 7),
        (ALT_B, 0x10),
        (ALT, NEIGHBORS),
        (DATA, 0xffff),
        (PULL, 0xffff),
        (DIR, 0xffff),
    ]);
    let clocks = Clocks::read(&mut bus).unwrap_or_else(|e| panic!("{e:?}"));
    let mut plan = PinPlan::default();
    plan.reserve_pad(Pad::Pb2)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let pwm = Pwm2::claim(&mut plan).unwrap_or_else(|e| panic!("{e:?}"));
    (bus, clocks, pwm)
}

#[test]
fn claim_rejects_channel_alias_in_both_orders() {
    let mut plan = PinPlan::default();
    assert_eq!(plan.reserve(Route::Pwm2Pb2), Ok(()));
    assert_eq!(Pwm2::claim(&mut plan).err(), Some(Conflict::Pwm(2)));
    assert_eq!(plan.reserve_pad(Pad::Pa2), Ok(()));
    let mut plan = PinPlan::default();
    assert!(Pwm2::claim(&mut plan).is_ok());
    assert_eq!(plan.reserve(Route::Pwm2Pb2), Err(Conflict::Pwm(2)));
    assert_eq!(plan.reserve_pad(Pad::Pb2), Ok(()));
}

#[test]
fn one_khz_updates_while_isolated_and_preserves_neighbors() {
    let (mut io, clocks, mut pwm) = setup();
    assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Ok(()));
    assert_eq!((io.value(LOW), io.value(HIGH)), (44_999, 14_999));
    assert_eq!(io.value(GATE), TIMER | GPIO | 7);
    assert_eq!(io.value(ALT), NEIGHBORS | 0x20);
    assert_eq!(io.value(CTRL), 15);
    io.writes.clear();
    assert_eq!(pwm.set_duty(&mut io, 750), Ok(()));
    assert_eq!((io.value(LOW), io.value(HIGH)), (14_999, 44_999));
    assert_eq!(io.value(ALT), NEIGHBORS | 0x20);
    assert_eq!(io.value(CTRL), 15);
    assert!(io.writes.contains(&(CTRL, 4)));
    assert_eq!(pwm.stop(&mut io), Ok(()));
    assert!(io.isolated());
    assert_eq!(io.value(CTRL), 4);
    assert_eq!(pwm.state(), Pwm2State::Stopped);
    io.writes.clear();
    io.mem.insert(GATE, 7 | GPIO);
    assert_eq!(
        pwm.start(&mut io, clocks, 1000, 1),
        Err(Error::InvalidConfig)
    );
    assert_eq!(io.writes, []);
    io.mem.insert(GATE, 7 | GPIO | TIMER);
    assert_eq!(pwm.start(&mut io, clocks, 1000, 1), Ok(()));
    assert_eq!(pwm.set_duty(&mut io, 999), Ok(()));
    assert_eq!((io.value(LOW), io.value(HIGH)), (59, 59_939));
}

#[test]
fn invalid_requests_and_live_conflicts_never_take_over() {
    let (mut io, clocks, mut pwm) = setup();
    for (hz, duty) in [
        (1000, 0),
        (1000, 1000),
        (0, 500),
        (1001, 500),
        (60_000_000, 500),
        (30_000_000, 1),
    ] {
        assert_eq!(
            pwm.start(&mut io, clocks, hz, duty),
            Err(Error::InvalidConfig)
        );
    }
    assert_eq!(pwm.set_duty(&mut io, 500), Err(Error::InvalidConfig));
    assert_eq!(pwm.state(), Pwm2State::Reserved);
    // Never ungate a timer which might resume an old waveform.
    io.mem
        .extend([(GATE, 7 | GPIO), (CTRL, 15), (ALT, NEIGHBORS | 0x20)]);
    assert_eq!(
        pwm.start(&mut io, clocks, 1000, 250),
        Err(Error::InvalidConfig)
    );
    assert_eq!(io.writes, []);
    io.mem.insert(ALT, NEIGHBORS);
    for (gates, alias, ctrl) in [
        (GPIO, 0x20, 0),
        (TIMER, 0x10, 1),
        (GPIO | TIMER, 0x20, 0),
        (GPIO | TIMER, 0x10, 1),
    ] {
        io.mem.insert(GATE, 7 | gates);
        io.mem.extend([(ALT_B, alias), (CTRL, ctrl)]);
        assert_eq!(
            pwm.start(&mut io, clocks, 1000, 500),
            Err(Error::InvalidConfig)
        );
        assert_eq!(pwm.state(), Pwm2State::Reserved);
    }
    assert_eq!(io.writes, []);
    io.mem.insert(CTRL, 0);
    assert_eq!(pwm.start(&mut io, clocks, 30_000_000, 500), Ok(()));
    assert_eq!((io.value(LOW), io.value(HIGH)), (0, 0));
    io.writes.clear();
    assert_eq!(
        pwm.start(&mut io, clocks, 1000, 100),
        Err(Error::InvalidConfig)
    );
    for duty in [0, 1, 1000, u16::MAX] {
        assert_eq!(pwm.set_duty(&mut io, duty), Err(Error::InvalidConfig));
    }
    assert_eq!(io.writes, []);
    assert_eq!(io.value(CTRL), 15);
}

fn assert_locked(
    io: &mut Bus,
    pwm: &mut Pwm2,
    clocks: Clocks,
    timer_stopped: bool,
    pin_isolated: bool,
) {
    assert_eq!(
        pwm.state(),
        Pwm2State::Fault {
            timer_stopped,
            pin_isolated
        }
    );
    let count = io.writes.len();
    let actual = pwm.readback(io);
    assert_eq!(actual.control.is_some_and(|v| v & 1 == 0), timer_stopped);
    assert_eq!(actual.pa2_low == Some(true), pin_isolated);
    assert_eq!(
        actual.pb2_pwm2,
        (io.value(GATE) & GPIO != 0).then_some(io.value(ALT_B) & 0x30 == 0x20)
    );
    assert_eq!(pwm.stop(io), Err(Error::RecoveryRequired));
    assert_eq!(
        pwm.start(io, clocks, 1000, 500),
        Err(Error::RecoveryRequired)
    );
    assert_eq!(pwm.set_duty(io, 500), Err(Error::RecoveryRequired));
    assert_eq!(io.writes.len(), count);
}

#[test]
fn cold_stop_is_verified_without_ever_starting_pwm() {
    let (mut io, clocks, mut pwm) = setup();
    assert_eq!(pwm.stop(&mut io), Ok(()));
    assert_eq!(pwm.state(), Pwm2State::Stopped);
    assert!(io.isolated());
    assert_eq!(io.value(CTRL), 4);
    assert!(!io.writes.iter().any(|&(a, v)| matches!(a, LOW | HIGH)
        || a == CTRL && v != 4
        || a == ALT && v & 0x30 == 0x20));
    let n = io.writes.len();
    assert_eq!(pwm.stop(&mut io), Ok(()));
    io.mem.insert(CTRL, 15);
    assert_eq!(pwm.stop(&mut io), Err(Error::Readback));
    assert_locked(&mut io, &mut pwm, clocks, false, true);
    assert_eq!(io.writes.len(), n);
    let (mut io, clocks, mut pwm) = setup();
    io.drop_write = Some((SET, 4 << 16));
    assert_eq!(pwm.stop(&mut io), Err(Error::Readback));
    assert_locked(&mut io, &mut pwm, clocks, true, false);
    assert!(!io.writes.iter().any(|&(a, v)| a == CTRL && v & 1 != 0));
    let (mut io, clocks, mut pwm) = setup();
    assert_eq!(pwm.stop(&mut io), Ok(()));
    assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Ok(()));
}

#[test]
fn failed_start_records_residuals_without_repeating_writes() {
    for (addr, value, stopped, isolated) in [
        (SET, 4 << 16, true, false),
        (CTRL, 14, true, true),
        (LOW, 44_999, true, true),
        (HIGH, 14_999, true, true),
        (CTRL, 15, true, true),
        (ALT, NEIGHBORS | 0x20, true, true),
    ] {
        let (mut io, clocks, mut pwm) = setup();
        io.drop_write = Some((addr, value));
        assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Err(Error::Readback));
        assert_eq!(io.writes.iter().filter(|&&w| w == (addr, value)).count(), 1);
        assert_eq!(io.value(CTRL) & 1, 0);
        assert_locked(&mut io, &mut pwm, clocks, stopped, isolated);
    }
}

#[test]
fn failed_mux_activation_stops_timer_and_restores_gpio_low() {
    let (mut io, clocks, mut pwm) = setup();
    io.corrupt_route = true;
    assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Err(Error::Readback));
    assert_eq!(io.value(CTRL), 4);
    assert!(io.isolated());
    assert_locked(&mut io, &mut pwm, clocks, true, true);
}

#[test]
fn stuck_stop_and_lost_gates_leave_independent_diagnostics() {
    for (gate, drop_write, stopped, isolated) in [
        (0, Some((CTRL, 4)), false, true),
        (0, Some((ALT, NEIGHBORS | 0x10)), true, false),
        (GPIO, None, true, false),
        (TIMER, None, false, true),
    ] {
        let (mut io, clocks, mut pwm) = setup();
        assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Ok(()));
        io.mem.insert(GATE, io.value(GATE) & !gate);
        io.drop_write = drop_write;
        io.writes.clear();
        assert_eq!(pwm.stop(&mut io), Err(Error::Readback));
        assert_eq!(io.isolated(), isolated);
        assert_eq!(io.value(CTRL) & 1 == 0, stopped);
        assert_locked(&mut io, &mut pwm, clocks, stopped, isolated);
        assert!(io.writes.iter().filter(|&&w| w == (CTRL, 4)).count() <= 1);
    }
}

#[test]
fn duty_update_stops_on_stale_alias_or_partial_reload() {
    for alias in [false, true] {
        let (mut io, clocks, mut pwm) = setup();
        assert_eq!(pwm.start(&mut io, clocks, 1000, 250), Ok(()));
        if alias {
            io.mem.insert(ALT_B, 0x20);
        } else {
            io.drop_write = Some((HIGH, 44_999));
        }
        io.writes.clear();
        assert_eq!(pwm.set_duty(&mut io, 750), Err(Error::Readback));
        assert!(!io.writes.contains(&(CTRL, 15)));
        assert!(io.isolated());
        assert_locked(&mut io, &mut pwm, clocks, true, true);
    }
}
