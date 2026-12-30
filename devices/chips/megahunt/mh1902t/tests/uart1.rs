//! UART1 register model. Offset 0 and 4 change banks with DLAB.
#![cfg(feature = "uart1")]

use mh1902t_chip::peripherals::{
    Access, Clocks, Register, Registers,
    uart1::{Error, IRQ, StartError, Uart1},
};
use std::collections::{BTreeMap, VecDeque};

const GATE: u32 = 0x4001_f004;
const RESET: u32 = 0x4001_f00c;
const PD: u32 = 0x4001_d18c;
const PD_DIR: u32 = 0x4001_d038;
const PD_PULL: u32 = 0x4001_d03c;
const DATA: u32 = 0x4001_7000;
const IER: u32 = DATA + 4;
const IIR: u32 = DATA + 8;
const LCR: u32 = DATA + 12;
const LSR: u32 = DATA + 20;
const USR: u32 = DATA + 0x7c;
const SFE: u32 = DATA + 0x98;

#[derive(Default)]
struct Model {
    registers: BTreeMap<u32, u32>,
    reads: Vec<u32>,
    writes: Vec<(u32, u32)>,
    dll: u32,
    dlh: u32,
    rx: VecDeque<u8>,
    sent: Vec<u8>,
    space: usize,
    irq: u32,
    errors: u32,
    busy: bool,
    stuck: Option<u32>,
    inhibit_stop: bool,
    residual: Option<u8>,
    receiving: bool,
    reset_window: usize,
    busy_samples: usize,
    line_lag: usize,
    pending_line: Option<(u32, usize)>,
}

impl Registers for Model {
    fn read(&mut self, r: Register) -> u32 {
        assert_eq!(r.access(), Access::Word);
        let a = r.address();
        self.reads.push(a);
        if self.registers.contains_key(&LCR) {
            self.reset_window = self.reset_window.saturating_sub(1);
        }
        match a {
            LCR => {
                if let Some((value, remaining)) = self.pending_line.take() {
                    if remaining == 0 {
                        self.registers.insert(LCR, value);
                    } else {
                        self.pending_line = Some((value, remaining - 1));
                    }
                }
                self.registers[&LCR]
            }
            DATA if self.registers[&LCR] & 128 != 0 => self.dll,
            IER if self.registers[&LCR] & 128 != 0 => self.dlh,
            DATA => u32::from(
                self.rx
                    .pop_front()
                    .unwrap_or_else(|| panic!("RBR underflow")),
            ),
            IIR => self.irq | 0xc0,
            LSR => {
                u32::from(!self.rx.is_empty())
                    | std::mem::take(&mut self.errors)
                    | if self.busy { 0x20 } else { 0x60 }
            }
            USR => {
                let active = self.receiving || self.busy_samples != 0;
                self.busy_samples = self.busy_samples.saturating_sub(1);
                (u32::from(self.space != 0) << 1) | u32::from(active)
            }
            _ => self.registers.get(&a).copied().unwrap_or_default(),
        }
    }
    fn write(&mut self, r: Register, v: u32) {
        assert_eq!(r.access(), Access::Word);
        let a = r.address();
        self.writes.push((a, v));
        if self.stuck == Some(a)
            || (self.inhibit_stop && a == IER && v == 0 && self.registers[&LCR] == 3)
        {
            return;
        }
        match a {
            RESET => {
                assert_eq!(v, 2, "only UART1 may be reset");
                self.pending_line = None;
                self.registers.extend([(LCR, 0), (IER, 0), (SFE, 0)]);
                self.rx.clear();
                self.busy = false;
                self.errors = 0;
                self.irq = 1;
            }
            DATA if self.registers[&LCR] & 128 != 0 => self.dll = v,
            IER if self.registers[&LCR] & 128 != 0 => self.dlh = v,
            DATA => {
                assert_eq!(self.registers[&LCR], 3);
                assert_ne!(self.space, 0, "full hardware FIFO");
                self.space -= 1;
                self.busy = true;
                self.sent.push(v.to_le_bytes()[0]);
            }
            IIR => {
                assert_eq!(v, 7);
                self.registers.insert(SFE, 1);
                self.rx.clear();
                if let Some(byte) = self.residual {
                    self.rx.push_back(byte);
                }
            }
            LCR if self.reset_window != 0 || self.busy_samples != 0 => {}
            LCR if self.line_lag != 0 => {
                assert!(
                    self.pending_line.is_none(),
                    "overwriting an unconfirmed LCR"
                );
                self.pending_line = Some((v, self.line_lag));
            }
            GATE | PD | PD_DIR | PD_PULL | IER | LCR => {
                self.registers.insert(a, v);
            }
            _ => panic!("unexpected register {a:#x}"),
        }
    }
}

fn bus() -> (Model, Clocks) {
    let mut io = Model::default();
    io.registers.extend([
        (0x4001_f02c, 48_000),
        (0x4001_f030, 24_000),
        (GATE, 0x30_0101),
        (PD, 0x1234_ffff),
    ]);
    let Ok(clock) = Clocks::read(&mut io) else {
        panic!("invalid fixture")
    };
    (io, clock)
}

#[test]
fn uart1_reset_window_and_late_line_readback_do_not_drop_rx_start() {
    // Independent ways to reproduce the board's !DLAB symptom. The synthetic
    // delays count MMIO samples, not a measured hardware reset duration.
    // The last case completes on the final poll of each 32-sample budget.
    for (reset, busy, lag) in [(3, 0, 0), (0, 7, 0), (0, 0, 3), (3, 7, 3), (0, 30, 31)] {
        let (mut io, c) = bus();
        io.registers.extend([(PD, 0x1234_f7ff), (PD_DIR, 0x20)]);
        io.reset_window = reset;
        io.busy_samples = busy;
        io.line_lag = lag;
        let mut port = Uart1::<8, 0>::new();
        assert_eq!(
            port.start_rx_only_detailed(&mut io, c, 115_200),
            Ok(()),
            "reset={reset}, busy={busy}, lag={lag}"
        );
        assert_eq!((io.dll, io.dlh, io.registers[&IER]), (13, 0, 5));
        assert_eq!(io.registers[&PD], 0x1234_f4ff);
        assert_eq!(io.reads.iter().filter(|&&r| r == LSR).count(), 1);
        let config: Vec<_> = io
            .writes
            .iter()
            .copied()
            .filter(|(reg, _)| matches!(*reg, RESET | LCR | DATA | IER))
            .collect();
        assert_eq!(
            config,
            [
                (RESET, 2),
                (LCR, 128),
                (DATA, 13),
                (IER, 0),
                (LCR, 0),
                (LCR, 3),
                (IER, 0),
                (IER, 5)
            ]
        );
        io.rx.push_back(0x5a);
        io.irq = 4;
        assert_eq!(port.on_interrupt(&mut io), Ok(()));
        let mut out = [0];
        assert_eq!(port.read(&mut out), Ok(1));
        assert_eq!(out, [0x5a]);
        assert_eq!(io.sent, [] as [u8; 0]);
    }
}

#[test]
fn uart1_busy_or_unconfirmed_bank_blocks_alias_writes_and_restores_route() {
    for (busy, lag, cause) in [
        (usize::MAX, 0, StartError::NotReady),
        (31, 0, StartError::NotReady),
        (0, usize::MAX, StartError::Dlab),
        (0, 32, StartError::Dlab),
    ] {
        let (mut io, c) = bus();
        io.registers.extend([(PD, 0x1234_f7ff), (PD_DIR, 0x20)]);
        io.busy_samples = busy;
        io.line_lag = lag;
        let mut port = Uart1::<8, 0>::new();
        assert_eq!(port.start_rx_only_detailed(&mut io, c, 115_200), Err(cause));
        assert!(io.reads.len() < 128);
        assert!(
            !io.reads
                .iter()
                .any(|&a| matches!(a, LSR | DATA | IER | RESET))
        );
        assert!(
            !io.writes
                .iter()
                .any(|&(a, _)| matches!(a, DATA | IER | IIR))
        );
        assert_eq!(
            io.writes.iter().filter(|&&(a, _)| a == LCR).count(),
            usize::from(cause == StartError::Dlab)
        );
        assert_eq!(
            (io.registers[&GATE], io.registers[&PD]),
            (0x30_0101, 0x1234_f7ff)
        );
        assert_eq!(port.on_interrupt(&mut io), Err(Error::NotRunning));
    }
}

#[test]
fn uart1_explicit_recovery_waits_for_idle_without_replaying_tx() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 2>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[1, 2])?;
    io.space = 1;
    io.irq = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(port.expire_tx(&mut io), Err(Error::TxTimeout));
    io.busy_samples = 6;
    io.line_lag = 3;
    port.recover(&mut io)?;
    assert_eq!(io.sent, [1]);
    assert!(
        port.fault()
            .is_some_and(|f| f.tx_uncertain && f.unsent == 1)
    );
    assert_eq!(io.registers[&IER], 5);
    Ok(())
}

#[test]
fn uart1_rx_only_never_routes_tx_even_during_recovery() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<8, 0>::new();
    // A zero TX queue does not grant access to an unverified TX pad.
    assert_eq!(
        port.start_rx_only(&mut io, c, 115_200),
        Err(Error::Readback)
    );
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
    io.registers.extend([(PD, 0x1234_f7ff), (PD_DIR, 0x20)]);
    port.start_rx_only(&mut io, c, 115_200)?;
    assert_eq!(io.registers[&PD], 0x1234_f4ff);
    assert_eq!(port.enqueue(&mut io, &[1]), Err(Error::Full));
    io.irq = 4;
    io.rx.extend([0, 0xab, 0xff]);
    port.on_interrupt(&mut io)?;
    let mut bytes = [0; 3];
    assert_eq!(port.read(&mut bytes)?, 3);
    assert_eq!(bytes, [0, 0xab, 0xff]);
    io.irq = 2;
    io.space = 16;
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Interrupt(2)));
    port.recover(&mut io)?;
    port.stop(&mut io)?;
    assert_eq!(io.registers[&PD], 0x1234_f7ff);
    assert_eq!(io.sent, [] as [u8; 0]);
    for &(a, v) in &io.writes {
        if a == PD {
            assert_eq!(v & 0xc00, 0x400);
        } else if a == IER {
            assert_eq!(v & 2, 0);
        }
    }
    Ok(())
}

#[test]
fn uart1_rx_only_rejects_output_and_lost_isolation() -> Result<(), Error> {
    // Detailed startup uses the same transaction and rollback as the ordinary
    // receiver. Never reread a clearing status register just to diagnose it.
    for (stuck, cause) in [
        (GATE, StartError::Gate),
        (PD, StartError::Mux),
        (LCR, StartError::Dlab),
        (DATA, StartError::Divisor),
        (IIR, StartError::Fifo),
        (IER, StartError::Arm),
    ] {
        let (mut io, c) = bus();
        let mut port = Uart1::<8, 0>::new();
        io.registers.extend([(PD, 0x1234_f7ff), (PD_DIR, 0x20)]);
        io.stuck = Some(stuck);
        assert_eq!(port.start_rx_only_detailed(&mut io, c, 115_200), Err(cause));
        assert_eq!(io.registers[&GATE], 0x30_0101);
        assert_eq!(io.registers[&PD], 0x1234_f7ff);
        assert!(!port.isolated());
        assert_eq!(
            io.reads.iter().filter(|&&r| r == LSR).count(),
            usize::from(stuck == IER)
        );
        assert_eq!(io.sent, [] as [u8; 0]);
        assert_eq!(
            port.start_rx_only(&mut io, c, 115_200),
            Err(Error::Readback)
        );
    }
    let (mut io, c) = bus();
    let mut port = Uart1::<8, 0>::new();
    io.registers.insert(PD, 0x1234_f7ff);
    assert_eq!(
        port.start_rx_only_detailed(&mut io, c, 115_200),
        Err(StartError::TxPad)
    );
    io.registers.insert(GATE, 0x30_0103);
    assert_eq!(
        port.start_rx_only_detailed(&mut io, c, 115_200),
        Err(StartError::ClockInUse)
    );
    io.registers.insert(GATE, 0x30_0101);
    assert_eq!(
        port.start_rx_only(&mut io, c, 115_200),
        Err(Error::Readback)
    );
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
    io.registers.insert(PD_DIR, 0x20);
    port.start_rx_only(&mut io, c, 115_200)?;
    io.irq = 6;
    io.errors = 8;
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Line(8)));
    io.registers.insert(PD_DIR, 0);
    let count = io.writes.len();
    assert_eq!(port.begin_recovery(&mut io), Err(Error::Readback));
    assert_eq!(io.writes.len(), count);
    assert_eq!(io.sent, [] as [u8; 0]);
    Ok(())
}

#[test]
fn uart1_gate_mux_divisor_and_stop() -> Result<(), Error> {
    let (mut io, clock) = bus();
    let mut port = Uart1::<5, 3>::new();
    port.start(&mut io, clock, 2400)?;
    assert_eq!(IRQ, 6);
    assert_eq!(io.registers[&GATE], 0x30_0103);
    assert_eq!(io.registers[&PD], 0x1234_f0ff);
    assert_eq!((io.dll, io.dlh), (0x71, 2));
    assert_eq!(io.registers[&LCR], 3);
    assert_eq!(io.registers[&IER], 5);
    assert_eq!(io.registers[&SFE], 1);
    assert_eq!(io.sent, [] as [u8; 0]);
    assert_eq!(port.start(&mut io, clock, 9600), Err(Error::Busy));
    io.registers.insert(PD, 0x8034_f0ff);
    io.registers.insert(GATE, 0x30_0123);
    port.stop(&mut io)?;
    assert_eq!(
        (io.registers[&PD], io.registers[&GATE]),
        (0x8034_ffff, 0x30_0121)
    );
    assert_eq!(io.registers[&IER], 0);
    let n = io.reads.len();
    assert_eq!(port.on_interrupt(&mut io), Err(Error::NotRunning));
    assert_eq!(io.reads.len(), n);
    port.start(&mut io, clock, 115_200)?;
    assert_eq!((io.dll, io.dlh), (13, 0));
    Ok(())
}

#[test]
fn uart1_rejects_bad_inputs_before_mmio() {
    let (mut io, c) = bus();
    let mut port = Uart1::<3, 3>::new();
    for rate in [0, 1, 1_100_000, u32::MAX] {
        assert_eq!(port.start(&mut io, c, rate), Err(Error::Baud));
    }
    assert_eq!(
        Uart1::<0, 1>::new().start(&mut io, c, 9600),
        Err(Error::Capacity)
    );
    assert_eq!(
        Uart1::<1, 0>::new().start(&mut io, c, 9600),
        Err(Error::Capacity)
    );
    assert_eq!(port.enqueue(&mut io, &[1]), Err(Error::NotRunning));
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
}

#[test]
fn uart1_irq_rx_timeout_and_ring_wrap() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<3, 1>::new();
    port.start(&mut io, c, 9600)?;
    io.irq = 4;
    io.rx.extend([1, 2, 3]);
    port.on_interrupt(&mut io)?;
    let mut dst = [0xcc; 4];
    assert_eq!(port.read(&mut dst[..2])?, 2);
    assert_eq!(dst, [1, 2, 0xcc, 0xcc]);
    io.irq = 12;
    io.rx.extend([4, 5]);
    port.on_interrupt(&mut io)?;
    assert_eq!(port.read(&mut dst)?, 3);
    assert_eq!(dst, [3, 4, 5, 0xcc]);
    assert_eq!(port.read(&mut dst)?, 0);
    assert_eq!(io.sent, [] as [u8; 0]);
    Ok(())
}

#[test]
fn uart1_tx_backpressure_and_physical_idle() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 3>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[10, 11, 12])?;
    assert_eq!(io.sent, [] as [u8; 0]);
    assert_eq!(io.registers[&IER], 7);
    assert_eq!(port.enqueue(&mut io, &[0xee]), Err(Error::Full));
    assert_eq!(port.rejected(), 1);
    assert!(!port.tx_idle(&mut io)?);
    io.irq = 2;
    io.space = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [10, 11]);
    assert_eq!(io.registers[&IER], 7);
    port.enqueue(&mut io, &[13, 14])?;
    io.space = 16;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [10, 11, 12, 13, 14]);
    assert_eq!(io.registers[&IER], 5);
    assert!(!port.tx_idle(&mut io)?);
    assert_eq!(port.stop(&mut io), Err(Error::Busy));
    io.busy = false;
    assert!(port.tx_idle(&mut io)?);
    port.enqueue(&mut io, &[15])?;
    assert_eq!(io.registers[&IER], 7);
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [10, 11, 12, 13, 14, 15]);
    Ok(())
}

#[test]
fn uart1_each_irq_moves_at_most_one_fifo() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<33, 33>::new();
    port.start(&mut io, c, 115_200)?;
    let bytes: Vec<u8> = (1..=33).collect();
    io.rx.extend(&bytes);
    io.irq = 4;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.rx.len(), 17);
    port.enqueue(&mut io, &bytes)?;
    io.space = usize::MAX;
    for n in [16, 32, 33] {
        io.irq = 2;
        port.on_interrupt(&mut io)?;
        assert_eq!(io.sent, bytes[..n]);
        if n != 33 {
            io.irq = if n == 16 { 4 } else { 12 };
            port.on_interrupt(&mut io)?;
            assert_eq!(io.registers[&IER], 7);
            assert_eq!(io.sent, bytes[..n]);
        }
    }
    assert_eq!(io.registers[&IER], 5);
    let mut received = [0; 33];
    assert_eq!(port.read(&mut received)?, 33);
    assert_eq!(received, bytes[..]);
    assert!(!port.tx_idle(&mut io)?);
    io.busy = false;
    assert!(port.tx_idle(&mut io)?);
    Ok(())
}

#[test]
fn uart1_unread_hardware_byte_blocks_stop() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<1, 1>::new();
    port.start(&mut io, c, 115_200)?;
    io.rx.push_back(7);
    assert_eq!(port.stop(&mut io), Err(Error::Busy));
    assert_eq!(io.registers[&IER], 5);
    io.irq = 4;
    port.on_interrupt(&mut io)?;
    assert_eq!(port.stop(&mut io), Err(Error::Busy));
    let mut dst = [0];
    assert_eq!(port.read(&mut dst)?, 1);
    assert_eq!(dst, [7]);
    port.stop(&mut io)
}

#[test]
fn uart1_failed_start_restores_only_owned_registers() {
    let (mut io, c) = bus();
    let mut port = Uart1::<3, 3>::new();
    io.registers.insert(GATE, 0x30_0103);
    assert_eq!(port.start(&mut io, c, 9600), Err(Error::Busy));
    assert_eq!(io.writes, [] as [(u32, u32); 0]);
    for a in [GATE, PD, LCR, DATA, IER, IIR] {
        let (mut io, c) = bus();
        io.stuck = Some(a);
        assert_eq!(port.start(&mut io, c, 115_200), Err(Error::Readback));
        assert_eq!(io.registers[&PD], 0x1234_ffff);
        assert_eq!(io.registers[&GATE], 0x30_0101);
        assert!(!port.isolated());
        assert_eq!(io.sent, [] as [u8; 0]);
        assert_eq!(port.enqueue(&mut io, &[1]), Err(Error::NotRunning));
    }
}

#[test]
fn uart1_stuck_irq_quarantines_without_retry() -> Result<(), Error> {
    for id in [0, 2, 4, 6, 7, 12, 15] {
        let (mut io, c) = bus();
        let mut port = Uart1::<1, 2>::new();
        port.start(&mut io, c, 9600)?;
        port.enqueue(&mut io, &[0xab])?;
        io.irq = id;
        assert_eq!(
            port.on_interrupt(&mut io),
            Err(Error::Interrupt(id.to_le_bytes()[0]))
        );
        assert_eq!(io.registers[&IER], 0);
        let writes = io.writes.len();
        assert_eq!(port.on_interrupt(&mut io), Err(Error::RecoveryRequired));
        assert_eq!(port.enqueue(&mut io, &[1]), Err(Error::RecoveryRequired));
        assert_eq!(io.writes.len(), writes);
        assert_eq!(io.sent, [] as [u8; 0]);
    }
    Ok(())
}

#[test]
fn uart1_partial_restore_retains_ownership() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 2>::new();
    port.start(&mut io, c, 115_200)?;
    io.stuck = Some(PD);
    assert_eq!(port.stop(&mut io), Err(Error::Readback));
    assert!(port.isolated());
    assert!(port.fault().is_some_and(|f| f.cleanup_failed));
    io.stuck = None;
    assert_eq!(
        port.start(&mut io, c, 115_200),
        Err(Error::RecoveryRequired)
    );
    Ok(())
}

#[test]
fn uart1_overflow_discards_partial_stream_until_recovery() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 1>::new();
    port.start(&mut io, c, 9600)?;
    io.rx.extend([1, 2, 3, 4]);
    io.irq = 4;
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Overflow));
    assert_eq!(port.overflows(), 1);
    assert_eq!(port.fault().map(|f| f.discarded_rx), Some(2));
    let mut dst = [0xee; 2];
    assert_eq!(port.read(&mut dst), Err(Error::RecoveryRequired));
    assert_eq!(dst, [0xee; 2]);
    port.recover(&mut io)?;
    assert_eq!(port.read(&mut dst)?, 0);
    port.on_interrupt(&mut io)?; // Pending NVIC entry, IIR now reports idle.
    io.rx.push_back(9);
    io.irq = 12;
    port.on_interrupt(&mut io)?;
    assert_eq!(port.read(&mut dst)?, 1);
    assert_eq!(dst, [9, 0xee]);
    assert_eq!(port.recover(&mut io), Err(Error::Busy));
    Ok(())
}

#[test]
fn uart1_lsr_errors_including_idle_poll_are_never_hidden() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<1, 2>::new();
    port.start(&mut io, c, 115_200)?;
    for bit in [2u8, 4, 8, 16, 128, 0x9e] {
        for id in [6, 4, 12, 1] {
            io.irq = id;
            io.errors = u32::from(bit);
            io.rx.push_back(42);
            let result = if id == 1 {
                port.tx_idle(&mut io).map(|_| ())
            } else {
                port.on_interrupt(&mut io)
            };
            assert_eq!(result, Err(Error::Line(bit)));
            assert_eq!(io.rx.len(), 1);
            assert_eq!(io.registers[&IER], 0);
            port.recover(&mut io)?;
            assert_eq!(io.registers[&IER], 5);
            assert!(io.rx.is_empty());
        }
    }
    Ok(())
}

#[test]
fn uart1_tx_deadline_keeps_unknown_bytes_out_of_next_transfer() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<4, 3>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[11, 12, 13])?;
    io.space = 1;
    io.irq = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(port.expire_tx(&mut io), Err(Error::TxTimeout));
    assert!(
        port.fault()
            .is_some_and(|f| f.tx_uncertain && f.unsent == 2)
    );
    assert_eq!(io.sent, [11]);
    port.recover(&mut io)?;
    io.space = 16;
    port.on_interrupt(&mut io)?;
    port.enqueue(&mut io, &[14])?;
    io.irq = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [11, 14]);
    io.busy = false;
    port.expire_tx(&mut io)?; // physical completion wins at the deadline
    port.enqueue(&mut io, &[15])?;
    assert_eq!(port.expire_tx(&mut io), Err(Error::TxTimeout));
    assert!(
        port.fault()
            .is_some_and(|f| !f.tx_uncertain && f.unsent == 1)
    );
    Ok(())
}

#[test]
fn uart1_recovery_failure_does_not_replace_first_cause() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<3, 2>::new();
    port.start(&mut io, c, 9600)?;
    io.irq = 6;
    io.inhibit_stop = true;
    io.errors = 8;
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Line(8)));
    assert!(port.fault().is_some_and(|f| f.cleanup_failed));
    io.inhibit_stop = false;
    io.stuck = Some(IIR);
    assert_eq!(port.recover(&mut io), Err(Error::Readback));
    assert_eq!(port.enqueue(&mut io, &[1]), Err(Error::RecoveryRequired));
    assert!(
        port.fault()
            .is_some_and(|f| f.cause == Error::Line(8) && f.cleanup_failed)
    );
    io.stuck = None;
    port.recover(&mut io)?;
    assert!(port.tx_idle(&mut io)?);
    assert!(
        port.fault()
            .is_some_and(|f| f.cause == Error::Line(8) && f.cleanup_failed)
    );
    Ok(())
}

#[test]
fn uart1_corrupted_bank_cannot_submit_or_mask_through_dlh() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 2>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[42])?;
    io.irq = 2;
    io.space = 1;
    io.registers.insert(LCR, 128);
    let before = io.writes.len();
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Readback));
    assert_eq!(io.writes.len(), before);
    assert_eq!(io.sent, [] as [u8; 0]);
    assert!(
        port.fault()
            .is_some_and(|f| f.cleanup_failed && !f.tx_uncertain && f.unsent == 1)
    );
    port.recover(&mut io)?;
    assert_eq!((io.dll, io.dlh), (13, 0));
    Ok(())
}

#[test]
fn uart1_baud_uses_best_valid_divisor() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 2>::new();
    // At 24 MHz, divisor 16 gives +3.09%, divisor 17 gives -2.97%.
    port.start(&mut io, c, 90_937)?;
    assert_eq!((io.dll, io.dlh), (17, 0));
    port.stop(&mut io)?;
    io.registers.insert(0x4001_f030, 8_000);
    let c = Clocks::read(&mut io).map_err(|_| Error::Baud)?;
    port.start(&mut io, c, 485_437)?;
    assert_eq!((io.dll, io.dlh), (1, 0));
    port.stop(&mut io)?;
    assert_eq!(port.start(&mut io, c, 485_436), Err(Error::Baud));
    Ok(())
}

#[test]
fn uart1_empty_tx_irq_is_not_progress() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<1, 1>::new();
    port.start(&mut io, c, 115_200)?;
    io.irq = 2;
    io.space = 16;
    assert_eq!(port.on_interrupt(&mut io), Err(Error::Interrupt(2)));
    assert_eq!(io.registers[&IER], 0);
    assert_eq!(port.on_interrupt(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(io.sent, [] as [u8; 0]);
    port.recover(&mut io)?;
    port.enqueue(&mut io, &[0x81])?;
    io.irq = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [0x81]);
    Ok(())
}

#[test]
fn uart1_recovery_rejects_residual_data_and_active_receiver() -> Result<(), Error> {
    for dirty in [true, false] {
        let (mut io, c) = bus();
        let mut port = Uart1::<3, 2>::new();
        port.start(&mut io, c, 115_200)?;
        io.receiving = true;
        assert_eq!(port.stop(&mut io), Err(Error::Busy));
        io.irq = 6;
        io.errors = 8;
        assert_eq!(port.on_interrupt(&mut io), Err(Error::Line(8)));
        io.residual = dirty.then_some(0xde);
        io.receiving = !dirty;
        assert_eq!(port.recover(&mut io), Err(Error::Readback));
        assert_eq!(io.registers[&IER], 0);
        assert_eq!(port.fault().map(|f| f.cause), Some(Error::Line(8)));
        let mut out = [0];
        assert_eq!(port.read(&mut out), Err(Error::RecoveryRequired));
        io.residual = None;
        io.receiving = false;
        port.recover(&mut io)?;
        io.rx.push_back(0xbe);
        io.irq = 4;
        port.on_interrupt(&mut io)?;
        assert_eq!(port.read(&mut out)?, 1);
        assert_eq!(out, [0xbe]);
    }
    Ok(())
}

#[test]
fn uart1_quiet_window_blocks_io_until_clean_commit() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<3, 2>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[0x11, 0x12])?;
    io.space = 1;
    io.irq = 2;
    port.on_interrupt(&mut io)?;
    assert_eq!(port.expire_tx(&mut io), Err(Error::TxTimeout));
    let first = port.fault();
    assert!(first.is_some_and(|f| f.unsent == 1 && f.tx_uncertain));
    port.begin_recovery(&mut io)?;
    assert!(port.settling());
    assert_eq!(io.registers[&IER], 0);
    let before = (io.reads.len(), io.writes.len());
    let mut out = [0xcc];
    assert_eq!(port.read(&mut out), Err(Error::RecoveryRequired));
    assert_eq!(out, [0xcc]);
    assert_eq!(port.enqueue(&mut io, &[2]), Err(Error::RecoveryRequired));
    assert_eq!(port.on_interrupt(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.expire_tx(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.stop(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.begin_recovery(&mut io), Err(Error::Busy));
    assert_eq!((io.reads.len(), io.writes.len()), before);
    io.rx.push_back(0xbb);
    assert_eq!(port.finish_recovery(&mut io), Err(Error::Readback));
    assert!(!port.settling());
    assert_eq!(io.registers[&IER], 0);
    port.begin_recovery(&mut io)?;
    io.stuck = Some(IER);
    assert_eq!(port.finish_recovery(&mut io), Err(Error::Readback));
    assert_eq!(io.registers[&IER], 0);
    assert_eq!(port.fault(), first);
    io.stuck = None;
    port.recover(&mut io)?;
    assert_eq!(port.read(&mut out)?, 0);
    port.enqueue(&mut io, &[0x22])?;
    io.irq = 2;
    io.space = 16;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.sent, [0x11, 0x22]);
    Ok(())
}

#[test]
fn uart1_lost_route_prevents_reset_rearm_and_release() -> Result<(), Error> {
    for (register, bit) in [(GATE, 2), (GATE, 1 << 20), (PD, 0x100), (PD, 0x800)] {
        for step in 0..3 {
            let (mut io, c) = bus();
            let mut port = Uart1::<3, 2>::new();
            port.start(&mut io, c, 115_200)?;
            if step != 2 {
                io.irq = 6;
                io.errors = 8;
                assert_eq!(port.on_interrupt(&mut io), Err(Error::Line(8)));
            }
            if step == 1 {
                port.begin_recovery(&mut io)?;
            }
            io.registers.insert(register, io.registers[&register] ^ bit);
            io.reads.clear();
            io.writes.clear();
            let result = match step {
                0 => port.begin_recovery(&mut io),
                1 => port.finish_recovery(&mut io),
                _ => port.stop(&mut io),
            };
            assert_eq!(result, Err(Error::Readback));
            assert!(io.reads.iter().all(|&reg| matches!(reg, GATE | PD)));
            assert_eq!(io.writes, [] as [(u32, u32); 0]);
            assert_eq!(port.on_interrupt(&mut io), Err(Error::RecoveryRequired));
            if step == 2 {
                assert!(port.isolated());
                assert!(port.fault().is_some_and(|f| f.cleanup_failed));
            } else {
                assert_eq!(port.fault().map(|f| f.cause), Some(Error::Line(8)));
            }
        }
    }
    Ok(())
}

#[test]
fn uart1_terminal_isolation_never_releases_a_live_route() -> Result<(), Error> {
    let (mut io, c) = bus();
    let mut port = Uart1::<2, 3>::new();
    port.start(&mut io, c, 115_200)?;
    port.enqueue(&mut io, &[1, 2])?;
    io.irq = 2;
    io.space = 1;
    port.on_interrupt(&mut io)?;
    io.rx.push_back(3);
    io.irq = 4;
    port.on_interrupt(&mut io)?;
    assert_eq!(io.registers[&IER], 7);
    io.receiving = true;
    io.writes.clear();
    port.isolate(&mut io)?;
    assert_eq!(io.writes, [(IER, 0)]);
    assert!(port.isolated());
    assert!(port.fault().is_some_and(|f| f.cause == Error::Aborted
        && f.tx_uncertain
        && f.unsent == 1
        && f.discarded_rx == 1
        && !f.cleanup_failed));
    assert_eq!(io.sent, [1]);
    assert_eq!(
        (io.registers[&GATE], io.registers[&PD]),
        (0x30_0103, 0x1234_f0ff)
    );
    let before = (io.reads.len(), io.writes.len());
    assert_eq!(port.enqueue(&mut io, &[3]), Err(Error::RecoveryRequired));
    assert_eq!(port.isolate(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.stop(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.recover(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(port.on_interrupt(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(before, (io.reads.len(), io.writes.len()));
    Ok(())
}

#[test]
fn uart1_failed_mask_is_never_retried_on_shutdown() -> Result<(), Error> {
    for normal_stop in [true, false] {
        let (mut io, c) = bus();
        let mut port = Uart1::<2, 2>::new();
        port.start(&mut io, c, 115_200)?;
        io.inhibit_stop = true;
        io.writes.clear();
        let result = if normal_stop {
            port.stop(&mut io)
        } else {
            port.isolate(&mut io)
        };
        assert_eq!(result, Err(Error::Readback));
        assert!(port.isolated());
        assert!(port.fault().is_some_and(|f| f.cleanup_failed));
        assert_eq!(io.writes, [(IER, 0)]);
        assert_eq!(io.registers[&IER], 5);
        assert_eq!(
            port.start(&mut io, c, 115_200),
            Err(Error::RecoveryRequired)
        );
        assert_eq!(io.writes, [(IER, 0)]);
    }
    Ok(())
}
