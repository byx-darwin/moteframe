//! UART2's mixed route and its independence from the other two ports.
#![cfg(feature = "uart2")]

use mh1902t_chip::{
    Conflict, Package, Pad, PinPlan, Route, UART2_PC10,
    peripherals::{
        Access, Clocks, Register, Registers,
        uart2::{Error, IRQ, StartError, Uart2},
    },
};
use std::collections::VecDeque;

const GATE: u32 = 0x4001_f004;
const RESET: u32 = 0x4001_f00c;
const PC: u32 = 0x4001_d188;
const DIR: u32 = 0x4001_d028;
const PULL: u32 = 0x4001_d02c;
const BASE: u32 = 0x4001_5000;
const OLD: u32 = 0x2aba_a5a5;
const ROUTED: u32 = 0xea8a_a5a5;
const GATES: u32 = 0x0030_0103;

#[test]
fn uart2_mixed_route_reserves_both_pads_atomically() -> Result<(), Conflict> {
    assert_eq!(UART2_PC10, [(Pad::Pc10, 0), (Pad::Pc15, 3)]);
    for (package, numbers) in [(Package::Qfn68, [34, 35]), (Package::Qfn88, [43, 48])] {
        assert_eq!(UART2_PC10.map(|(p, _)| p.number(package)), numbers);
    }
    for route in [Route::Spi1, Route::Uart2] {
        let mut plan = PinPlan::default();
        plan.reserve(route)?;
        assert_eq!(plan.reserve_uart2_pc10(), Err(Conflict::Pad(Pad::Pc15)));
        plan.reserve_pad(Pad::Pc10)?;
        let mut other = PinPlan::default();
        other.reserve_uart2_pc10()?;
        assert_eq!(other.reserve(route), Err(Conflict::Pad(Pad::Pc15)));
        other.reserve_pad(Pad::Pc13)?;
        other.reserve(Route::Jtag)?;
        other.reserve(Route::Uart0)?;
        other.reserve(Route::Uart1)?;
    }
    let mut plan = PinPlan::default();
    plan.reserve_pad(Pad::Pc10)?;
    assert_eq!(plan.reserve_uart2_pc10(), Err(Conflict::Pad(Pad::Pc10)));
    plan.reserve_pad(Pad::Pc15)
}

#[derive(Default)]
struct Bank {
    lcr: u32,
    divisor: [u32; 2],
    ier: u32,
    fifo: u32,
    irq: u32,
    error: u32,
    busy: bool,
    rx_busy: bool,
    mask_writes: usize,
    lsr_reads: usize,
    space: usize,
    rx: VecDeque<u8>,
    tx: Vec<u8>,
    resets: u32,
}

impl Bank {
    fn read(&mut self, offset: u32) -> u32 {
        match offset {
            0 | 4 if self.lcr == 128 => self.divisor[(offset / 4) as usize],
            0 => u32::from(self.rx.pop_front().unwrap_or_else(|| panic!("RX empty"))),
            4 => self.ier,
            8 => self.irq | 0xc0,
            12 => self.lcr,
            20 => {
                self.lsr_reads += 1;
                std::mem::take(&mut self.error)
                    | u32::from(!self.rx.is_empty())
                    | if self.busy { 0x20 } else { 0x60 }
            }
            0x7c => (u32::from(self.space > 0) << 1) | u32::from(self.rx_busy || self.busy),
            0x98 => self.fifo,
            _ => panic!("unexpected read {offset:x}"),
        }
    }

    fn write(&mut self, offset: u32, value: u32) {
        match offset {
            0 | 4 if self.lcr == 128 => self.divisor[(offset / 4) as usize] = value,
            0 if self.lcr == 3 && self.space > 0 => {
                self.tx.push(value.to_le_bytes()[0]);
                self.space -= 1;
                self.busy = true;
            }
            4 if self.lcr == 3 => {
                self.mask_writes += usize::from(value == 0);
                self.ier = value;
            }
            8 if value == 7 => self.fifo = 1,
            12 => self.lcr = value,
            _ => panic!("unexpected write {offset:x}={value:x}"),
        }
    }

    fn reset(&mut self) {
        *self = Self {
            tx: std::mem::take(&mut self.tx),
            resets: self.resets + 1,
            ..Self::default()
        };
    }
}

#[derive(Default)]
struct Bus {
    gate: u32,
    pc: u32,
    dir: u32,
    pull: u32,
    u2: Bank,
    #[cfg(feature = "uart1")]
    pd: u32,
    #[cfg(feature = "uart1")]
    u1: Bank,
    writes: Vec<(u32, u32)>,
    stuck: Option<u32>,
    stuck_restore: bool,
    initial_error: u32,
    mask_mismatch_once: bool,
}

impl Registers for Bus {
    fn read(&mut self, r: Register) -> u32 {
        assert_eq!(r.access(), Access::Word);
        match r.address() {
            0x4001_f02c => 48_000,
            0x4001_f030 => 24_000,
            GATE => self.gate,
            PC => self.pc,
            DIR => self.dir,
            PULL => self.pull,
            0x4001_5004 if self.u2.lcr == 3 && std::mem::take(&mut self.mask_mismatch_once) => 1,
            a @ 0x4001_5000..=0x4001_5098 if self.gate & 4 != 0 => self.u2.read(a - BASE),
            #[cfg(feature = "uart1")]
            0x4001_d18c => self.pd,
            #[cfg(feature = "uart1")]
            a @ 0x4001_7000..=0x4001_7098 if self.gate & 2 != 0 => self.u1.read(a - 0x4001_7000),
            a => panic!("unexpected read {a:x}"),
        }
    }

    fn write(&mut self, r: Register, value: u32) {
        assert_eq!(r.access(), Access::Word);
        let a = r.address();
        self.writes.push((a, value));
        if self.stuck == Some(a) || (self.stuck_restore && a == PC && value == OLD) {
            return;
        }
        match a {
            GATE => self.gate = value,
            PC => self.pc = value,
            RESET if value == 4 && self.gate & 4 != 0 => {
                self.u2.reset();
                self.u2.error = self.initial_error;
            }
            0x4001_5000..=0x4001_5098 if self.gate & 4 != 0 => self.u2.write(a - BASE, value),
            #[cfg(feature = "uart1")]
            0x4001_d18c => self.pd = value,
            #[cfg(feature = "uart1")]
            RESET if value == 2 && self.gate & 2 != 0 => self.u1.reset(),
            #[cfg(feature = "uart1")]
            0x4001_7000..=0x4001_7098 if self.gate & 2 != 0 => {
                self.u1.write(a - 0x4001_7000, value);
            }
            _ => panic!("unexpected write {a:x}={value:x}"),
        }
    }
}

fn bus() -> (Bus, Clocks) {
    let mut io = Bus {
        gate: GATES,
        pc: OLD,
        ..Bus::default()
    };
    let Ok(clock) = Clocks::read(&mut io) else {
        panic!("fixture clocks")
    };
    (io, clock)
}

#[test]
fn uart2_mux_divisor_and_masked_restore() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<3, 3>::new();
    p.start(&mut io, clock, 2400)?;
    assert_eq!(IRQ, 29);
    assert_eq!((io.gate, io.pc, io.u2.resets), (GATES | 4, ROUTED, 1));
    assert_eq!(
        (io.u2.divisor, io.u2.lcr, io.u2.ier, io.u2.fifo),
        ([113, 2], 3, 5, 1)
    );
    assert_eq!(io.u2.tx, [] as [u8; 0]);
    // A different owner changes PC13 and a separate peripheral gate.
    io.pc ^= 3 << 26;
    io.gate |= 1 << 9;
    p.stop(&mut io)?;
    assert_eq!(
        (io.pc, io.gate, io.u2.ier),
        (OLD ^ (3 << 26), GATES | (1 << 9), 0)
    );
    assert_eq!(p.on_interrupt(&mut io), Err(Error::NotRunning));
    Ok(())
}

#[test]
fn uart2_preflight_rejects_without_writes() {
    let (mut io, clock) = bus();
    let mut p = Uart2::<3, 4>::new();
    for rate in [0, 1, 1_100_000, u32::MAX] {
        assert_eq!(p.start(&mut io, clock, rate), Err(Error::Baud));
    }
    assert_eq!(
        Uart2::<0, 2>::new().start(&mut io, clock, 9600),
        Err(Error::Capacity)
    );
    assert_eq!(
        Uart2::<2, 0>::new().start(&mut io, clock, 9600),
        Err(Error::Capacity)
    );
    io.gate |= 4;
    assert_eq!(p.start(&mut io, clock, 9600), Err(Error::Busy));
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
}

#[test]
fn uart2_setup_alias_and_rollback_faults() {
    for (stuck, reason) in [
        (GATE, StartError::Gate),
        (PC, StartError::Mux),
        (BASE, StartError::Divisor),
        (BASE + 4, StartError::Divisor),
        (BASE + 8, StartError::Fifo),
        (BASE + 12, StartError::Dlab),
    ] {
        let (mut io, clock) = bus();
        io.stuck = Some(stuck);
        let mut p = Uart2::<4, 4>::new();
        assert_eq!(p.start_detailed(&mut io, clock, 2400), Err(reason));
        assert_eq!((io.pc, io.gate), (OLD, GATES));
        assert!(io.u2.tx.is_empty() && !p.isolated());
        if stuck == BASE + 12 {
            assert!(io.writes.iter().all(|(a, _)| ![BASE, BASE + 4].contains(a)));
        }
    }
    let (mut io, clock) = bus();
    io.stuck = Some(BASE + 12);
    io.stuck_restore = true;
    let mut p = Uart2::<4, 4>::new();
    assert_eq!(p.start(&mut io, clock, 115_200), Err(Error::Readback));
    assert!(p.isolated() && p.fault().is_some_and(|f| f.cleanup_failed));
    assert_eq!(
        p.start(&mut io, clock, 115_200),
        Err(Error::RecoveryRequired)
    );
}

#[test]
fn uart2_start_line_error_survives_failed_rollback() {
    for failed in [false, true] {
        let (mut io, clock) = bus();
        io.initial_error = 0x18;
        io.stuck_restore = failed;
        let mut p = Uart2::<4, 4>::new();
        assert_eq!(p.start(&mut io, clock, 115_200), Err(Error::Readback));
        assert_eq!((io.u2.lsr_reads, io.u2.error), (1, 0));
        assert_eq!(p.isolated(), failed);
        assert_eq!(
            p.fault().map(|f| (f.cause, f.cleanup_failed)),
            Some((Error::Line(0x18), failed))
        );
        let (mut io, clock) = bus();
        io.initial_error = 0x18;
        io.stuck_restore = failed;
        let mut detailed = Uart2::<4, 4>::new();
        assert_eq!(
            detailed.start_detailed(&mut io, clock, 115_200),
            Err(StartError::Line(0x18))
        );
        assert_eq!(io.u2.lsr_reads, 1);
        assert_eq!(detailed.fault(), p.fault());
    }
}

#[test]
fn uart2_recovery_does_not_retry_uncertain_mask() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<4, 4>::new();
    p.start(&mut io, clock, 115_200)?;
    io.u2.error = 8;
    assert_eq!(p.tx_idle(&mut io), Err(Error::Line(8)));
    io.mask_mismatch_once = true;
    assert_eq!(p.begin_recovery(&mut io), Err(Error::Readback));
    // Count IER only after reset, never the DLH write to the same address.
    assert_eq!(io.u2.mask_writes, 1);
    assert!(!p.settling());
    assert!(
        p.fault()
            .is_some_and(|f| f.cause == Error::Line(8) && f.cleanup_failed)
    );
    assert_eq!(p.enqueue(&mut io, &[1]), Err(Error::RecoveryRequired));
    p.recover(&mut io)?;
    assert_eq!(io.u2.ier, 5);
    assert!(p.fault().is_some_and(|f| f.cleanup_failed));
    Ok(())
}

#[test]
fn uart2_rx_only_preserves_parked_pc15() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<3, 0>::new();
    assert_eq!(
        p.start_rx_only_detailed(&mut io, clock, 9600),
        Err(StartError::TxPad)
    );
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
    io.pc |= 1 << 30;
    io.dir = 1 << 15;
    p.start_rx_only(&mut io, clock, 9600)?;
    assert_eq!(io.pc, 0x6a8a_a5a5);
    assert_eq!(p.enqueue(&mut io, &[1]), Err(Error::Full));
    io.u2.irq = 6;
    io.u2.error = 2;
    assert_eq!(p.on_interrupt(&mut io), Err(Error::Line(2)));
    io.pull = 1 << 15;
    assert_eq!(p.begin_recovery(&mut io), Err(Error::Readback));
    io.pull = 0;
    p.recover(&mut io)?;
    assert_eq!(io.u2.tx, [] as [u8; 0]);
    assert!(io.writes.iter().all(|&(a, v)| a != PC || v >> 30 == 1));
    p.stop(&mut io)
}

#[test]
fn uart2_interleaved_ring_wrap_and_physical_idle() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<3, 3>::new();
    p.start(&mut io, clock, 115_200)?;
    p.enqueue(&mut io, &[1, 2, 3])?;
    assert_eq!(p.enqueue(&mut io, &[4]), Err(Error::Full));
    assert_eq!((p.rejected(), io.u2.ier), (1, 7));
    io.u2.space = 2;
    io.u2.irq = 2;
    p.on_interrupt(&mut io)?;
    io.u2.irq = 12;
    io.u2.rx.extend([0xff, 0, 0x80]);
    p.on_interrupt(&mut io)?;
    let mut dst = [0; 3];
    assert_eq!(p.read(&mut dst[..2])?, 2);
    assert_eq!(dst, [0xff, 0, 0]);
    io.u2.rx.extend([4, 5]);
    io.u2.irq = 4;
    p.on_interrupt(&mut io)?;
    assert_eq!(p.read(&mut dst)?, 3);
    assert_eq!(dst, [0x80, 4, 5]);
    p.enqueue(&mut io, &[4, 5])?;
    io.u2.irq = 2;
    io.u2.space = 3;
    p.on_interrupt(&mut io)?;
    assert_eq!(io.u2.tx, [1, 2, 3, 4, 5]);
    assert_eq!(io.u2.ier, 5);
    assert!(!p.tx_idle(&mut io)?);
    assert_eq!(p.stop(&mut io), Err(Error::Busy));
    io.u2.busy = false;
    p.expire_tx(&mut io)?;
    p.stop(&mut io)
}

#[test]
fn uart2_bounded_irq_and_rx_overflow_invalidate_stream() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<16, 17>::new();
    p.start(&mut io, clock, 115_200)?;
    p.enqueue(&mut io, &[42; 17])?;
    io.u2.space = 17;
    io.u2.irq = 2;
    p.on_interrupt(&mut io)?;
    assert_eq!(io.u2.tx.len(), 16);
    io.u2.rx.extend(0..17);
    io.u2.irq = 4;
    p.on_interrupt(&mut io)?;
    assert_eq!(io.u2.rx.len(), 1);
    assert_eq!(p.on_interrupt(&mut io), Err(Error::Overflow));
    assert_eq!((p.overflows(), io.u2.ier), (1, 0));
    assert!(
        p.fault()
            .is_some_and(|f| f.discarded_rx == 16 && f.unsent == 1 && f.tx_uncertain)
    );
    let mut dst = [7];
    assert_eq!(p.read(&mut dst), Err(Error::RecoveryRequired));
    assert_eq!(dst, [7]);
    p.recover(&mut io)?;
    assert_eq!(p.read(&mut dst)?, 0);
    assert!(p.tx_idle(&mut io)?);
    assert_eq!(io.u2.tx.len(), 16);
    Ok(())
}

#[test]
fn uart2_error_quiet_window_and_first_cause() -> Result<(), Error> {
    for bits in [2, 4, 8, 16, 128] {
        let (mut io, clock) = bus();
        let mut p = Uart2::<4, 4>::new();
        p.start(&mut io, clock, 115_200)?;
        io.u2.error = bits;
        io.stuck = Some(BASE + 4);
        let first = Error::Line(bits.to_le_bytes()[0]);
        assert_eq!(p.tx_idle(&mut io), Err(first));
        io.stuck = None;
        p.begin_recovery(&mut io)?;
        io.u2.rx.push_back(7);
        assert_eq!(p.finish_recovery(&mut io), Err(Error::Readback));
        assert_eq!(p.enqueue(&mut io, &[1]), Err(Error::RecoveryRequired));
        assert!(
            p.fault()
                .is_some_and(|f| f.cause == first && f.cleanup_failed)
        );
        // An active receiver with TEMT set and no byte in RBR yet.
        p.begin_recovery(&mut io)?;
        io.u2.rx_busy = true;
        assert_eq!(p.finish_recovery(&mut io), Err(Error::Readback));
        assert_eq!(io.u2.ier, 0);
        assert_eq!(p.fault().map(|f| f.cause), Some(first));
        p.recover(&mut io)?;
        assert_eq!(io.u2.ier, 5);
        io.u2.rx_busy = true;
        assert_eq!(p.stop(&mut io), Err(Error::Busy));
        io.u2.rx_busy = false;
        p.stop(&mut io)?;
    }
    Ok(())
}

#[test]
fn uart2_timeout_and_invalid_bank_never_replay() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut p = Uart2::<4, 4>::new();
    p.start(&mut io, clock, 115_200)?;
    p.enqueue(&mut io, &[0xaa, 0xbb])?;
    io.u2.irq = 2;
    io.u2.space = 1;
    p.on_interrupt(&mut io)?;
    assert_eq!(p.expire_tx(&mut io), Err(Error::TxTimeout));
    assert!(p.fault().is_some_and(|f| f.tx_uncertain && f.unsent == 1));
    p.recover(&mut io)?;
    p.enqueue(&mut io, &[0xcc])?;
    io.u2.irq = 2;
    io.u2.lcr = 128;
    io.writes.clear();
    assert_eq!(p.on_interrupt(&mut io), Err(Error::Readback));
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
    p.recover(&mut io)?;
    assert_eq!(io.u2.tx, [0xaa]);
    Ok(())
}

#[test]
fn uart2_lost_pin_blocks_release_and_recovery() -> Result<(), Error> {
    for bit in [1 << 20, 1 << 30] {
        let (mut io, clock) = bus();
        let mut p = Uart2::<4, 4>::new();
        p.start(&mut io, clock, 115_200)?;
        io.u2.irq = 2;
        assert_eq!(p.on_interrupt(&mut io), Err(Error::Interrupt(2)));
        io.pc ^= bit;
        let n = io.writes.len();
        assert_eq!(p.begin_recovery(&mut io), Err(Error::Readback));
        assert_eq!(io.writes.len(), n);
        let mut other = Uart2::<4, 4>::new();
        assert_eq!(other.start(&mut io, clock, 115_200), Err(Error::Busy));
        io.pc ^= bit;
        p.recover(&mut io)?;
        io.pc ^= bit;
        assert_eq!(p.stop(&mut io), Err(Error::Readback));
        assert!(p.isolated());
    }
    Ok(())
}

#[cfg(feature = "uart1")]
#[test]
fn uart2_fault_does_not_reset_or_drain_uart1() -> Result<(), Error> {
    use mh1902t_chip::peripherals::uart1::Uart1;
    let (mut io, clock) = bus();
    io.gate &= !2;
    io.pd = 0x1234_ffff;
    let mut a = Uart1::<4, 4>::new();
    let mut b = Uart2::<4, 4>::new();
    a.start(&mut io, clock, 115_200)?;
    b.start(&mut io, clock, 9600)?;
    a.enqueue(&mut io, &[7, 8])?;
    io.u1.rx.push_back(9);
    io.u1.irq = 12;
    a.on_interrupt(&mut io)?;
    io.u2.irq = 6;
    io.u2.error = 8;
    assert_eq!(b.on_interrupt(&mut io), Err(Error::Line(8)));
    b.recover(&mut io)?;
    b.stop(&mut io)?;
    assert_eq!(
        (io.u1.resets, io.u1.ier, io.pd, io.gate),
        (1, 7, 0x1234_f0ff, GATES)
    );
    let mut data = [0];
    assert_eq!(a.read(&mut data)?, 1);
    assert_eq!(data, [9]);
    io.u1.irq = 2;
    io.u1.space = 2;
    a.on_interrupt(&mut io)?;
    assert_eq!(io.u1.tx, [7, 8]);
    io.u1.busy = false;
    a.stop(&mut io)
}

#[cfg(feature = "uart1")]
#[test]
fn uart2_shared_gpio_owner_must_stop_last() -> Result<(), Error> {
    use mh1902t_chip::peripherals::uart1::Uart1;
    let (mut io, clock) = bus();
    io.gate = 0;
    let mut a = Uart1::<1, 1>::new();
    let mut b = Uart2::<1, 1>::new();
    b.start(&mut io, clock, 115_200)?;
    a.start(&mut io, clock, 115_200)?;
    assert_eq!(b.stop(&mut io), Err(Error::Busy));
    assert_eq!(io.gate, 0x10_0006);
    a.stop(&mut io)?;
    assert_eq!(io.gate, 0x10_0004);
    b.stop(&mut io)?;
    assert_eq!(io.gate, 0);
    Ok(())
}
