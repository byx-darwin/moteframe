//! GPIOC edge-latch replay. Model write-one-to-clear independently of the driver.
#![cfg(feature = "edges")]

use mh1902t_chip::{
    Conflict, Pad, PinPlan, Route,
    peripherals::{
        Access, Error, Register, Registers,
        edges::{Channel, Counter, Edge, IRQ, State, snapshot_pair},
        gpio::Pull,
    },
};
use std::collections::BTreeMap;

const GATE: u32 = 0x4001_f004;
const DATA: u32 = 0x4001_d020;
const SET: u32 = DATA + 4;
const DIR: u32 = DATA + 8;
const PULL: u32 = DATA + 12;
const ALT: u32 = 0x4001_d188;
const TYPE: u32 = 0x4001_d810;
const STATUS: u32 = TYPE + 4;

#[derive(Default)]
struct Bank {
    words: BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    ignore: Option<u32>,
    drop_first: Option<u32>,
    on_clear: u32,
    clear_group: bool,
    reads: usize,
}

impl Bank {
    fn new() -> Self {
        let mut io = Self::default();
        io.words.extend([
            (GATE, 1 << 20),
            (DATA, 1),
            (ALT, 0x3210),
            (DIR, 0x80),
            (PULL, 0x82),
            (TYPE, 0x5010),
            (STATUS, 0x8000),
        ]);
        io
    }

    fn edge(&mut self, pin: u8, rising: bool) {
        let trigger = if rising { 1 } else { 2 };
        if self.words[&TYPE] & (trigger << (2 * pin)) != 0 {
            *self.words.entry(STATUS).or_default() |= 1 << pin;
        }
    }

    fn acks(&self) -> Vec<u32> {
        self.writes
            .iter()
            .filter_map(|&(a, b)| (a == STATUS).then_some(b))
            .collect()
    }
}

impl Registers for Bank {
    fn read(&mut self, reg: Register) -> u32 {
        self.reads += 1;
        assert_eq!(reg.access(), Access::Word);
        assert!(matches!(
            reg.address(),
            GATE | DATA | DIR | PULL | ALT | TYPE | STATUS
        ));
        self.words[&reg.address()]
    }
    fn write(&mut self, reg: Register, val: u32) {
        assert_eq!(reg.access(), Access::Word);
        let addr = reg.address();
        self.writes.push((addr, val));
        if self.drop_first == Some(addr) {
            self.drop_first = None;
            return;
        }
        if self.ignore == Some(addr) {
            return;
        }
        match addr {
            STATUS => {
                assert!(val == 1 || val == 2);
                let mask = if self.clear_group { 0xffff } else { val };
                self.words
                    .insert(STATUS, (self.words[&STATUS] & !mask) | self.on_clear);
            }
            SET => {
                self.words
                    .insert(DATA, (self.words[&DATA] | (val & 0xffff)) & !(val >> 16));
            }
            TYPE | DIR | PULL | ALT => {
                self.words.insert(addr, val);
            }
            _ => panic!("unexpected register"),
        }
    }
}

fn claim(plan: &mut PinPlan, channel: Channel) -> Counter {
    let Ok(counter) = Counter::claim(plan, channel) else {
        panic!("unexpected conflict")
    };
    counter
}

#[test]
fn edge_reservations_preserve_jtag_and_reject_aliases() -> Result<(), Conflict> {
    assert_eq!(IRQ, 15);
    let mut protected = PinPlan::default();
    for (ch, pad) in [(Channel::Pc0, Pad::Pc0), (Channel::Pc1, Pad::Pc1)] {
        assert_eq!(
            Counter::claim(&mut protected, ch).err(),
            Some(Conflict::Pad(pad))
        );
        let mut plan = PinPlan::with_debug_pad_reuse();
        plan.reserve(Route::Jtag)?;
        assert_eq!(
            Counter::claim(&mut plan, ch).err(),
            Some(Conflict::Pad(pad))
        );
        let mut plan = PinPlan::with_debug_pad_reuse();
        let _owner = Counter::claim(&mut plan, ch)?;
        assert_eq!(plan.reserve_pad(pad), Err(Conflict::Pad(pad)));
        assert_eq!(
            Counter::claim(&mut plan, ch).err(),
            Some(Conflict::Pad(pad))
        );
        assert!(plan.reserve(Route::Jtag).is_err());
        plan.reserve(Route::Uart0)?;
        plan.reserve(Route::Uart1)?;
        #[cfg(feature = "uart2")]
        plan.reserve_uart2_pc10()?;
        plan.reserve(Route::Pwm2Pa2)?;
        plan.reserve_pad(Pad::Pb2)?;
    }
    protected.reserve(Route::Jtag)
}

#[test]
fn simultaneous_edges_count_independently_and_restore_debug() -> Result<(), Error> {
    let mut plan = PinPlan::with_debug_pad_reuse();
    let mut a = claim(&mut plan, Channel::Pc0);
    let mut b = claim(&mut plan, Channel::Pc1);
    let mut io = Bank::new();
    let original = io.words.clone();
    assert!(!a.on_irq(&mut io)?);
    assert_eq!(a.stop(&mut io), Err(Error::InvalidConfig));
    assert_eq!(io.reads, 0);
    a.start(&mut io, Edge::Rising, Pull::Up)?;
    b.start(&mut io, Edge::Falling, Pull::Floating)?;
    assert_eq!(io.words[&TYPE], 0x5019);
    assert_eq!(io.words[&ALT], 0x3215);
    assert_eq!(io.words[&DIR], 0x83);
    assert_eq!(io.words[&PULL], 0x81);
    io.edge(0, false);
    io.edge(1, true);
    assert!(!a.on_irq(&mut io)?);
    assert!(!b.on_irq(&mut io)?);
    assert_eq!(io.acks(), []);
    io.edge(1, false);
    io.edge(0, true);
    assert!(a.on_irq(&mut io)?);
    assert_eq!(io.words[&STATUS], 0x8002);
    assert!(b.on_irq(&mut io)?);
    assert_eq!(io.acks(), [1, 2]);
    assert!(!a.on_irq(&mut io)?);
    a.stop(&mut io)?;
    assert_eq!(io.words[&TYPE], 0x5018);
    assert_eq!(io.words[&ALT], 0x3214);
    io.edge(0, true);
    io.edge(1, false);
    assert!(!a.on_irq(&mut io)?);
    assert!(b.on_irq(&mut io)?);
    let Some((x, y)) = snapshot_pair(&a, &b) else {
        panic!()
    };
    assert_eq!((x.events, y.events, x.wraps, y.wraps), (1, 2, 0, 0));
    assert!(!x.gap && !y.gap);
    b.stop(&mut io)?;
    let writes = io.writes.len();
    b.stop(&mut io)?;
    assert_eq!(io.writes.len(), writes);
    assert_eq!(io.words, original);
    assert_eq!(b.state(), State::Stopped);
    assert_eq!(plan.reserve_pad(Pad::Pc1), Err(Conflict::Pad(Pad::Pc1)));
    Ok(())
}

fn single() -> Counter {
    claim(&mut PinPlan::with_debug_pad_reuse(), Channel::Pc0)
}

#[test]
fn reject_foreign_routes_and_invalid_configuration_before_writing() {
    for (addr, value) in [
        (GATE, 0),
        (ALT, 1),
        (ALT, 2),
        (ALT, 3),
        (TYPE, 1),
        (TYPE, 2),
        (TYPE, 3),
    ] {
        let mut io = Bank::new();
        io.words.insert(addr, value);
        let mut ch = single();
        assert_eq!(
            ch.start(&mut io, Edge::Both, Pull::Floating),
            Err(Error::InvalidConfig)
        );
        assert_eq!(io.writes, []);
        assert_eq!(ch.state(), State::Reserved);
    }
    let mut io = Bank::new();
    assert_eq!(
        single().start(&mut io, Edge::Both, Pull::Down),
        Err(Error::InvalidConfig)
    );
    assert_eq!(io.reads, 0);
    assert_eq!(io.writes, []);
}

#[test]
fn stale_and_final_edges_are_discarded_and_reported() -> Result<(), Error> {
    let mut io = Bank::new();
    io.words.insert(STATUS, 0x8003);
    let mut ch = single();
    ch.start(&mut io, Edge::Both, Pull::Up)?;
    assert_eq!(io.words[&STATUS], 0x8002);
    assert_eq!(io.acks(), [1]);
    assert!(ch.snapshot().is_some_and(|s| s.gap && s.events == 0));
    let n = io.writes.len();
    assert_eq!(
        ch.start(&mut io, Edge::Falling, Pull::Up),
        Err(Error::InvalidConfig)
    );
    assert_eq!(io.writes.len(), n);
    for rising in [true, false] {
        io.edge(0, rising);
        assert!(ch.on_irq(&mut io)?);
    }
    io.edge(0, true);
    ch.stop(&mut io)?;
    assert_eq!(io.words[&STATUS], 0x8002);
    assert!(ch.snapshot().is_some_and(|s| s.gap && s.events == 2));
    assert_eq!(
        ch.start(&mut io, Edge::Both, Pull::Up),
        Err(Error::InvalidConfig)
    );
    Ok(())
}

#[test]
fn a_late_neighbor_is_preserved_and_same_pin_pulses_can_coalesce() -> Result<(), Error> {
    let mut ch = single();
    let mut io = Bank::new();
    ch.start(&mut io, Edge::Both, Pull::Floating)?;
    io.on_clear = 2;
    io.edge(0, true);
    io.edge(0, false);
    assert!(ch.on_irq(&mut io)?);
    assert_eq!(io.words[&STATUS], 0x8002);
    assert!(!ch.on_irq(&mut io)?);
    assert!(ch.snapshot().is_some_and(|s| s.events == 1));
    assert_eq!(io.acks(), [1]);
    Ok(())
}

#[test]
fn failed_edge_setup_restores_debug_without_retry() {
    for addr in [DIR, PULL, ALT, TYPE] {
        let mut ch = single();
        let mut io = Bank::new();
        let saved = io.words.clone();
        io.drop_first = Some(addr);
        assert_eq!(
            ch.start(&mut io, Edge::Both, Pull::Up),
            Err(Error::Readback)
        );
        assert_eq!(ch.state(), State::Stopped);
        assert!(ch.snapshot().is_some_and(|s| !s.gap));
        assert_eq!(io.words, saved);
        assert_eq!(
            ch.start(&mut io, Edge::Both, Pull::Up),
            Err(Error::InvalidConfig)
        );
    }
}

#[test]
fn ambiguous_ack_never_double_counts_or_retries() -> Result<(), Error> {
    for reapplied in [true, false] {
        let mut io = Bank::new();
        let mut ch = single();
        ch.start(&mut io, Edge::Both, Pull::Floating)?;
        io.edge(0, true);
        if reapplied {
            io.on_clear = 1;
        } else {
            io.ignore = Some(STATUS);
        }
        let reads = io.reads;
        assert_eq!(ch.on_irq(&mut io), Err(Error::Readback));
        assert!(io.reads - reads <= 10);
        assert_eq!(ch.state(), State::Fault);
        assert!(ch.snapshot().is_some_and(|s| s.gap && s.events == 0));
        assert_eq!(ch.on_irq(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(io.words[&TYPE], 0x5010);
        assert_eq!(ch.state(), State::RestoreFailed);
        assert_eq!(io.acks(), [1]);
        let n = io.writes.len();
        assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(io.writes.len(), n);
    }
    Ok(())
}

#[test]
fn stale_ack_failure_does_not_arm_or_release_the_source() {
    let mut ch = single();
    let mut io = Bank::new();
    io.words.insert(STATUS, 1);
    io.ignore = Some(STATUS);
    assert_eq!(
        ch.start(&mut io, Edge::Both, Pull::Floating),
        Err(Error::Readback)
    );
    assert_eq!(ch.state(), State::RestoreFailed);
    assert_eq!(io.words[&ALT], 0x3210);
    assert_eq!(io.acks(), [1]);
    assert!(io.writes.iter().all(|&(addr, _)| addr != TYPE));
}

#[test]
fn invalidated_input_or_clock_blocks_irq_credit() -> Result<(), Error> {
    for (addr, value) in [(ALT, 3), (DIR, 0), (PULL, 1), (TYPE, 2), (GATE, 0)] {
        let mut ch = single();
        let mut io = Bank::new();
        ch.start(&mut io, Edge::Rising, Pull::Floating)?;
        io.edge(0, true);
        io.words.insert(addr, value);
        let writes = io.writes.len();
        assert_eq!(ch.on_irq(&mut io), Err(Error::Readback));
        assert_eq!(io.writes.len(), writes);
        assert!(ch.snapshot().is_some_and(|s| s.gap && s.events == 0));
        assert_eq!(ch.state(), State::Fault);
        assert_eq!(ch.on_irq(&mut io), Err(Error::RecoveryRequired));
        if matches!(addr, ALT | TYPE | GATE) {
            assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
            assert_eq!(io.words[&addr], value);
        }
    }
    Ok(())
}

#[test]
fn stop_fault_is_terminal_and_retains_ownership() -> Result<(), Error> {
    for addr in [TYPE, STATUS, ALT, DIR, PULL] {
        let mut ch = single();
        let mut io = Bank::new();
        ch.start(&mut io, Edge::Rising, Pull::Up)?;
        io.edge(0, true);
        io.ignore = Some(addr);
        assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(ch.state(), State::RestoreFailed);
        assert!(ch.snapshot().is_some_and(|s| s.gap));
        let n = io.writes.len();
        assert_eq!(ch.on_irq(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(io.writes.len(), n);
    }
    Ok(())
}

#[test]
fn stuck_direction_cannot_confirm_debug_restore() {
    let mut io = Bank::new();
    io.ignore = Some(DIR);
    let mut ch = single();
    assert_eq!(
        ch.start(&mut io, Edge::Both, Pull::Up),
        Err(Error::Readback)
    );
    assert_eq!(ch.state(), State::RestoreFailed);
    assert!(io.writes.iter().all(|&(addr, _)| addr == DIR));
}

#[test]
fn shutdown_detects_lost_configuration_without_irq() -> Result<(), Error> {
    for (addr, value) in [
        (TYPE, 0),
        (TYPE, 2),
        (ALT, 3),
        (DIR, 0),
        (PULL, 1),
        (GATE, 0),
    ] {
        let mut io = Bank::new();
        let mut ch = single();
        ch.start(&mut io, Edge::Rising, Pull::Floating)?;
        io.words.insert(addr, value);
        let n = io.writes.len();
        assert_eq!(ch.stop(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(ch.state(), State::RestoreFailed);
        assert!(ch.snapshot().is_some_and(|s| s.gap));
        assert_eq!(io.words[&addr], value);
        assert!(io.writes[n..].iter().all(|&(reg, _)| reg == TYPE));
    }
    Ok(())
}

#[test]
fn faulty_ack_isolated_from_other_pending_source() -> Result<(), Error> {
    let mut io = Bank::new();
    let mut plan = PinPlan::with_debug_pad_reuse();
    let mut a = claim(&mut plan, Channel::Pc0);
    let mut b = claim(&mut plan, Channel::Pc1);
    a.start(&mut io, Edge::Both, Pull::Floating)?;
    b.start(&mut io, Edge::Both, Pull::Up)?;
    io.edge(0, true);
    io.edge(1, true);
    io.on_clear = 1;
    assert_eq!(a.on_irq(&mut io), Err(Error::Readback));
    assert!(b.on_irq(&mut io)?);
    assert_eq!(io.acks(), [1, 2]);
    let Some((x, y)) = snapshot_pair(&a, &b) else {
        panic!()
    };
    assert!(x.gap && !y.gap);
    assert_eq!((x.events, y.events), (0, 1));
    assert_eq!(a.stop(&mut io), Err(Error::RecoveryRequired));
    b.stop(&mut io)?;
    assert_eq!(io.words[&TYPE], 0x5010);
    assert_eq!(io.words[&STATUS], 0x8001);
    Ok(())
}

#[test]
fn ack_losing_an_already_pending_neighbor_faults_the_dispatch() -> Result<(), Error> {
    let mut io = Bank::new();
    let mut ch = single();
    ch.start(&mut io, Edge::Rising, Pull::Floating)?;
    io.words.insert(STATUS, 3);
    io.clear_group = true;
    assert_eq!(ch.on_irq(&mut io), Err(Error::Readback));
    assert!(ch.snapshot().is_some_and(|s| s.gap && s.events == 0));
    assert_eq!(ch.state(), State::Fault);
    assert_eq!(io.acks(), [1]);
    assert_eq!(io.words[&STATUS], 0);
    ch.stop(&mut io)?;
    assert_eq!(io.acks(), [1]);
    Ok(())
}
