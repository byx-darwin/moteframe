//! External ADC0 transactions with independent GPIOC and conversion models.
#![cfg(feature = "external-adc")]

use mh1902t_chip::{
    Conflict, Pad, PinPlan, Route,
    peripherals::{
        Access, Error, Register, Registers,
        adc::external::{AcquireError, Channel, External, State},
    },
};
use std::collections::BTreeMap;

const GATES: u32 = 0x4001_f004;
const GPIO: u32 = 1 << 20;
const ADC: u32 = 1 << 30;
const RESET: u32 = 0x4001_f00c;
const ALT: u32 = 0x4001_d188;
const DIR: u32 = 0x4001_d028;
const PULL: u32 = DIR + 4;
const TRIGGER: u32 = 0x4001_d810;
const CONTROL: u32 = 0x4001_4000;
const STATUS: u32 = CONTROL + 4;
const FIFO: u32 = CONTROL + 8;
const DATA: u32 = CONTROL + 12;
const REF: u32 = CONTROL + 24;
const TRIM: u32 = 0x4000_800b;
const LOW: u32 = TRIM + 2;
const HIGH: u32 = TRIM + 3;

#[derive(Default)]
struct Bank {
    mem: BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    reads: Vec<u32>,
    ready: Option<usize>,
    polls: usize,
    inject: Option<(u32, usize)>,
    change: Option<(u32, u32)>,
    second: Option<(u32, usize)>,
    early: bool,
    overflow: bool,
    stale: bool,
    unstable: Option<u32>,
}

impl Bank {
    fn new() -> Self {
        let mut io = Self {
            ready: Some(1),
            ..Self::default()
        };
        io.mem.extend([
            (GATES, GPIO | 2),
            (DIR, 0x23),
            (PULL, 0xb2),
            (ALT, 0x4000_0405),
            (TRIGGER, 0x8009),
            (TRIM, 0xd5),
            (LOW, 0xfe),
            (HIGH, 0xff),
            (DATA, 0x1042),
        ]);
        io
    }

    fn routing(&self) -> [u32; 5] {
        [ALT, DIR, PULL, TRIGGER, GATES].map(|k| self.mem[&k])
    }
    fn at(&self, addr: u32) -> Vec<u32> {
        self.writes
            .iter()
            .filter(|(a, _)| *a == addr)
            .map(|(_, v)| *v)
            .collect()
    }
}

impl Registers for Bank {
    fn read(&mut self, r: Register) -> u32 {
        let k = r.address();
        self.reads.push(k);
        if [TRIM, LOW, HIGH].contains(&k) {
            assert_eq!(r.access(), Access::TrimByte);
            if self.unstable == Some(k) && self.reads.iter().filter(|&&a| a == k).count() == 2 {
                return self.mem[&k] ^ 1;
            }
        } else {
            assert_eq!(r.access(), Access::Word);
        }
        if (CONTROL..=REF).contains(&k) {
            assert_ne!(self.mem[&GATES] & ADC, 0);
        }
        if k == DATA
            && let Some((addr, value)) = self.change
        {
            self.mem.insert(addr, value);
        }
        if k == STATUS {
            if self.early && self.mem[&CONTROL] & 0x140 == 0x140 {
                return 1;
            }
            if self.mem[&CONTROL] & 0x140 == 0x40 {
                self.polls += 1;
                return if self.overflow {
                    3
                } else {
                    u32::from(self.ready.is_some_and(|n| self.polls >= n))
                };
            }
            return u32::from(self.stale);
        }
        self.mem.get(&k).copied().unwrap_or_default()
    }
    fn write(&mut self, r: Register, v: u32) {
        let k = r.address();
        assert_eq!(r.access(), Access::Word);
        assert!(matches!(
            k,
            GATES | DIR | PULL | ALT | RESET | CONTROL | FIFO | REF
        ));
        if matches!(k, CONTROL | FIFO | REF | RESET) {
            assert_ne!(self.mem[&GATES] & ADC, 0);
        }
        self.writes.push((k, v));
        if [self.inject, self.second].contains(&Some((k, self.at(k).len()))) {
            return;
        }
        if k == RESET {
            assert_eq!(v, ADC);
            self.polls = 0;
            self.mem
                .extend([(CONTROL, 0x8000), (REF, 0x180), (FIFO, 5)]);
            return;
        }
        self.mem.insert(k, v);
    }
}

#[test]
fn external_adc_default_jtag_and_pin_conflicts_are_atomic() {
    let mut io = Bank::new();
    let mut debug = PinPlan::with_debug_pad_reuse();
    assert_eq!(debug.reserve(Route::Jtag), Ok(()));
    for mut plan in [PinPlan::default(), debug] {
        assert!(matches!(
            External::acquire(&mut plan, &mut io, Channel::Pc4),
            Err(AcquireError::Conflict(Conflict::Pad(Pad::Pc4)))
        ));
        assert_eq!(io.writes, []);
        assert!(plan.reserve_pad(Pad::Pc5).is_ok());
        assert!(matches!(
            External::acquire(&mut plan, &mut io, Channel::Pc5),
            Err(AcquireError::Conflict(Conflict::Pad(Pad::Pc5)))
        ));
    }
}

#[test]
fn external_adc_two_routes_preserve_peers_and_release() {
    let mut io = Bank::new();
    let original = io.routing();
    let mut plan = PinPlan::with_debug_pad_reuse();
    assert_eq!(plan.reserve_pad(Pad::Pc0), Ok(()));
    assert_eq!(plan.reserve_pad(Pad::Pc1), Ok(()));
    for (ch, n) in [(Channel::Pc4, 4), (Channel::Pc5, 5)] {
        io.writes.clear();
        let mut input = acquire(&mut plan, &mut io, ch);
        assert_eq!(input.state(), State::Ready);
        assert_eq!(input.sample(2), Ok(68));
        assert_eq!(input.sample(1), Ok(68));
        assert_eq!(input.release(), Ok(()));
        assert_eq!(input.state(), State::Released);
        assert_eq!(input.sample(1), Err(Error::InvalidConfig));
        assert_eq!(input.release(), Ok(()));
        assert_eq!(io.routing(), original);
        assert_eq!(io.at(RESET), [ADC; 2]);
        assert_eq!(io.at(REF), [0x195; 2]);
        assert_eq!(io.at(FIFO), [0; 2]);
        let base = 0x8018 | n;
        assert_eq!(
            io.at(CONTROL),
            [base | 0x100, base | 0x140, base | 0x40, base, base | 0x100].repeat(2)
        );
        let mask = 3 << (2 * n);
        assert_eq!(
            io.at(ALT),
            [(original[0] & !mask) | (2 << (2 * n)), original[0]]
        );
    }
    assert_eq!(plan.reserve_pad(Pad::Pc0), Err(Conflict::Pad(Pad::Pc0)));
    assert_eq!(plan.reserve_pad(Pad::Pc1), Err(Conflict::Pad(Pad::Pc1)));
    assert!(plan.reserve_pad(Pad::Pc4).is_ok() && plan.reserve_pad(Pad::Pc5).is_ok());
}

fn acquire<'a>(plan: &'a mut PinPlan, io: &'a mut Bank, ch: Channel) -> External<'a, Bank> {
    let Ok(loan) = External::acquire(plan, io, ch) else {
        panic!("unexpected ADC handoff failure")
    };
    loan
}

#[test]
fn external_adc_pc5_keeps_full_debug_and_prior_gate() -> Result<(), Error> {
    let mut plan = PinPlan::default();
    assert_eq!(plan.reserve(Route::Jtag), Ok(()));
    let mut io = Bank::new();
    io.mem
        .extend([(GATES, GPIO | ADC | 8), (CONTROL, 0x11e), (FIFO, 0)]);
    let old = io.routing();
    let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
    assert_eq!(input.sample(1), Ok(68));
    input.release()?;
    assert_eq!(io.routing(), old);
    assert_eq!(io.at(GATES), []);
    assert_eq!(io.mem[&CONTROL] & 0x17f, 0x11d);
    assert_eq!(plan.reserve_pad(Pad::Pc4), Err(Conflict::Pad(Pad::Pc4)));
    Ok(())
}

#[test]
fn external_adc_refuses_live_or_unknown_handoffs() {
    for (ch, k, v) in [
        (Channel::Pc4, ALT, 0x100),
        (Channel::Pc5, ALT, 0),
        (Channel::Pc5, DIR, 0),
        (Channel::Pc5, ALT, 0x800),
        (Channel::Pc4, GATES, 0),
        (Channel::Pc5, TRIGGER, 1 << 10),
        (Channel::Pc4, CONTROL, 0x19),
        (Channel::Pc5, CONTROL, 0x140),
        (Channel::Pc4, CONTROL, 0x120),
        (Channel::Pc5, FIFO, 1),
        (Channel::Pc5, FIFO, 4),
    ] {
        let mut plan = PinPlan::with_debug_pad_reuse();
        let mut io = Bank::new();
        io.mem
            .extend([(GATES, GPIO | ADC), (CONTROL, 0x100), (k, v)]);
        assert_eq!(
            External::acquire(&mut plan, &mut io, ch).err(),
            Some(AcquireError::Setup(Error::InvalidConfig))
        );
        assert_eq!(io.writes, []);
        assert_eq!(plan.reserve(Route::Jtag), Ok(()));
        assert_eq!(plan.reserve_pad(Pad::Pc5), Ok(()));
    }
}

#[test]
fn external_adc_acquisition_rolls_back_only_owned_fields() {
    for addr in [DIR, PULL, ALT] {
        let mut plan = PinPlan::with_debug_pad_reuse();
        let mut io = Bank::new();
        let original = io.routing();
        io.inject = Some((addr, 1));
        assert_eq!(
            External::acquire(&mut plan, &mut io, Channel::Pc4).err(),
            Some(AcquireError::Setup(Error::Readback))
        );
        assert_eq!(io.routing(), original);
        assert_eq!(io.at(RESET), []);
        assert_eq!(plan.reserve(Route::Jtag), Ok(()));
    }
}

#[test]
fn external_adc_rollback_failure_retains_converter_and_pin() {
    let mut plan = PinPlan::with_debug_pad_reuse();
    let mut io = Bank::new();
    io.inject = Some((ALT, 1));
    io.second = Some((PULL, 2));
    assert_eq!(
        External::acquire(&mut plan, &mut io, Channel::Pc4).err(),
        Some(AcquireError::Isolated(Error::Readback))
    );
    assert_eq!(plan.reserve(Route::Jtag), Err(Conflict::Pad(Pad::Pc4)));
    assert_eq!(
        External::acquire(&mut plan, &mut io, Channel::Pc5).err(),
        Some(AcquireError::Busy)
    );
    assert_eq!(io.at(PULL).len(), 2);
}

#[test]
fn external_adc_otp_offset_is_signed_and_saturates() -> Result<(), Error> {
    for (raw, offset, expected) in [
        (80u32, 12i16, 68),
        (0x1001, 3, 0),
        (0x3ff, -5, 1023),
        (100, i16::MIN, 1023),
        (123, i16::MAX, 0),
    ] {
        let mut plan = PinPlan::default();
        let mut io = Bank::new();
        let [lo, hi] = offset.to_le_bytes();
        io.mem
            .extend([(DATA, raw), (LOW, u32::from(lo)), (HIGH, u32::from(hi))]);
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(1), Ok(expected));
        input.release()?;
        assert_eq!(
            io.reads
                .iter()
                .copied()
                .filter(|v| [TRIM, LOW, HIGH].contains(v))
                .collect::<Vec<_>>(),
            [TRIM, LOW, HIGH].repeat(2)
        );
    }
    Ok(())
}

#[test]
fn external_adc_unstable_trim_prevents_start() -> Result<(), Error> {
    for byte in [TRIM, LOW, HIGH] {
        let mut io = Bank::new();
        let mut plan = PinPlan::default();
        io.unstable = Some(byte);
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(1), Err(Error::Readback));
        assert_eq!(input.state(), State::Fault);
        input.release()?;
        assert_eq!(io.at(REF), []);
        assert!(io.at(CONTROL).iter().all(|v| v & 64 == 0));
        assert!(!io.reads.contains(&DATA));
    }
    Ok(())
}

#[test]
fn external_adc_zero_and_last_poll_boundary() -> Result<(), Error> {
    let mut plan = PinPlan::default();
    let mut io = Bank::new();
    io.ready = Some(3);
    let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
    assert_eq!(input.sample(0), Err(Error::InvalidConfig));
    assert_eq!(input.state(), State::Ready);
    assert_eq!(input.sample(3), Ok(68));
    input.release()?;
    assert_eq!(io.at(RESET), [ADC]);
    assert_eq!(io.polls, 3);
    assert_eq!(io.reads.iter().filter(|&&k| k == DATA).count(), 1);
    Ok(())
}

#[test]
fn external_adc_timeout_requires_release_before_reacquisition() -> Result<(), Error> {
    let mut plan = PinPlan::with_debug_pad_reuse();
    let mut io = Bank::new();
    let original = io.routing();
    io.ready = Some(4);
    let mut input = acquire(&mut plan, &mut io, Channel::Pc4);
    assert_eq!(input.sample(3), Err(Error::Timeout));
    assert_eq!(input.state(), State::Fault);
    assert_eq!(input.sample(1), Err(Error::RecoveryRequired));
    input.release()?;
    assert_eq!(io.polls, 3);
    assert_eq!(io.routing(), original);
    assert!(!io.reads.contains(&DATA));
    assert_eq!(io.at(RESET), [ADC]);
    let mut next = acquire(&mut plan, &mut io, Channel::Pc4);
    assert_eq!(next.sample(4), Ok(68));
    next.release()
}

#[test]
fn external_adc_stale_and_overflow_never_publish_data() -> Result<(), Error> {
    for (stale, overflow, early) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut plan = PinPlan::default();
        let mut io = Bank::new();
        io.stale = stale;
        io.overflow = overflow;
        io.early = early;
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(2), Err(Error::Transfer));
        assert_eq!(input.state(), State::Fault);
        input.release()?;
        assert!(!io.reads.contains(&DATA));
        assert_eq!(io.polls, usize::from(overflow));
        assert_eq!(io.mem[&CONTROL] & 0x140, 0x100);
    }
    Ok(())
}

#[test]
fn external_adc_rejects_configuration_and_start_write_faults() -> Result<(), Error> {
    for (k, n) in [(REF, 1), (CONTROL, 1), (CONTROL, 2), (CONTROL, 3)] {
        let mut plan = PinPlan::default();
        let mut io = Bank::new();
        io.inject = Some((k, n));
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(2), Err(Error::Readback));
        assert_eq!(input.state(), State::Fault);
        input.release()?;
        assert!(!io.reads.contains(&DATA));
        assert_eq!(io.mem[&CONTROL] & 0x140, 0x100);
        assert_eq!(io.mem[&GATES] & ADC, 0);
        assert_eq!(io.at(RESET), [ADC]);
    }
    Ok(())
}

#[test]
fn external_adc_stop_failure_preserves_first_error_and_blocks_both_routes() {
    for (k, n) in [(CONTROL, 4), (CONTROL, 5), (GATES, 2)] {
        for (when, expected) in [(None, Error::Timeout), (Some(1), Error::Readback)] {
            let mut plan = PinPlan::with_debug_pad_reuse();
            let mut io = Bank::new();
            io.ready = when;
            io.inject = Some((k, n));
            let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
            assert_eq!(input.sample(1), Err(expected));
            assert_eq!(input.state(), State::Isolated);
            assert_eq!(input.sample(1), Err(Error::RecoveryRequired));
            assert_eq!(input.release(), Err(Error::RecoveryRequired));
            assert_eq!(
                External::acquire(&mut plan, &mut io, Channel::Pc4).err(),
                Some(AcquireError::Busy)
            );
            assert_eq!(io.at(RESET), [ADC]);
            assert_eq!(io.at(CONTROL).len(), 5);
            assert_eq!(io.mem[&GATES] & ADC, ADC);
            assert_eq!(io.mem[&ALT] >> 10 & 3, 2);
        }
    }
}

#[test]
fn external_adc_restore_failure_and_abandonment_keep_reservation() {
    for ignored in [Some((ALT, 2)), Some((DIR, 2)), Some((PULL, 2)), None] {
        let mut io = Bank::new();
        let mut plan = PinPlan::with_debug_pad_reuse();
        io.inject = ignored;
        {
            let mut input = acquire(&mut plan, &mut io, Channel::Pc4);
            if ignored.is_some() {
                assert_eq!(input.release(), Err(Error::Readback));
                assert_eq!(input.state(), State::Isolated);
                assert_eq!(input.release(), Err(Error::RecoveryRequired));
            }
        }
        assert_eq!(plan.reserve(Route::Jtag), Err(Conflict::Pad(Pad::Pc4)));
        assert_eq!(
            External::acquire(&mut plan, &mut io, Channel::Pc5).err(),
            Some(AcquireError::Busy)
        );
        if let Some((k, n)) = ignored {
            assert_eq!(io.at(k).len(), n);
        }
    }
}

#[test]
fn external_adc_gate_loss_or_stolen_mux_quarantines_instead_of_rewriting() {
    for (addr, value) in [
        (ALT, 0x300),
        (DIR, 0),
        (PULL, 0x10),
        (TRIGGER, 0x100),
        (GATES, 0),
    ] {
        let mut io = Bank::new();
        let mut plan = PinPlan::with_debug_pad_reuse();
        io.change = Some((addr, value));
        let mut input = acquire(&mut plan, &mut io, Channel::Pc4);
        assert_eq!(input.sample(1), Err(Error::Readback));
        assert_eq!(input.state(), State::Isolated);
        assert_eq!(input.release(), Err(Error::RecoveryRequired));
        assert_eq!(io.at(ALT).len(), 1);
        assert_eq!(io.at(RESET), [ADC]);
    }
}

#[test]
fn external_adc_irq_or_fifo_drift_isolated_before_regating() {
    for initially_on in [true, false] {
        for change in [(CONTROL, 0x807d), (FIFO, 1), (FIFO, 4)] {
            let mut plan = PinPlan::with_debug_pad_reuse();
            let mut io = Bank::new();
            if initially_on {
                io.mem
                    .extend([(GATES, GPIO | ADC), (CONTROL, 0x100), (FIFO, 0)]);
            }
            io.change = Some(change);
            let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
            assert_eq!(input.sample(1), Err(Error::Readback));
            assert_eq!(input.state(), State::Isolated);
            assert_eq!(input.release(), Err(Error::RecoveryRequired));
            assert_eq!(io.mem[&GATES] & ADC, ADC);
            assert_eq!(io.mem[&CONTROL] & 0x140, 0x100);
            assert_eq!(plan.reserve_pad(Pad::Pc5), Err(Conflict::Pad(Pad::Pc5)));
            assert_eq!(
                External::acquire(&mut plan, &mut io, Channel::Pc4).err(),
                Some(AcquireError::Busy)
            );
        }
    }
}

#[test]
fn external_adc_failed_gate_or_fifo_setup_is_not_retried() {
    for register in [GATES, FIFO] {
        let mut plan = PinPlan::default();
        let mut io = Bank::new();
        io.inject = Some((register, 1));
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(1), Err(Error::Readback));
        assert_eq!(input.state(), State::Isolated);
        assert_eq!(input.release(), Err(Error::RecoveryRequired));
        assert_eq!(io.at(register).len(), 1);
        assert_eq!(io.at(RESET).len(), usize::from(register == FIFO));
        assert_eq!(io.mem[&GATES] & ADC != 0, register == FIFO);
        assert!(!io.reads.contains(&DATA));
    }
}

#[test]
fn external_adc_corrupt_trim_or_channel_discards_completed_sample() -> Result<(), Error> {
    for change in [(REF, 0), (CONTROL, 0x805c)] {
        let mut plan = PinPlan::default();
        let mut io = Bank::new();
        io.change = Some(change);
        let mut input = acquire(&mut plan, &mut io, Channel::Pc5);
        assert_eq!(input.sample(1), Err(Error::Readback));
        assert_eq!(input.state(), State::Fault);
        input.release()?;
        assert_eq!(io.at(RESET), [ADC]);
        assert_eq!(io.mem[&GATES] & ADC, 0);
    }
    Ok(())
}
