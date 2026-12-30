//! Simulator-only UART2 fixture. Independent PC bank, FIFO contents, IRQ and
//! byte counters make accidental access to the UART1 fixture observable.
use super::super::{
    fail, optional,
    uart2::{self, UART2_PORT as PORT},
};
use super::{AtomicU32, Bus, GATE, Relaxed, asm, fault};
use mh1902t_chip::peripherals::uart2::Error;

const BIT: u32 = 1 << 29;
const OLD_PC: u32 = 0x2aba_a5a5;
const ACTIVE_PC: u32 = 0xea8a_a5a5;
static PC: AtomicU32 = AtomicU32::new(OLD_PC);
static LCR: AtomicU32 = AtomicU32::new(0);
static LAG: AtomicU32 = AtomicU32::new(0);
static LAG_READS: AtomicU32 = AtomicU32::new(0);
static DLL: AtomicU32 = AtomicU32::new(0);
static IER: AtomicU32 = AtomicU32::new(0);
static FIFO: AtomicU32 = AtomicU32::new(0);
static ID: AtomicU32 = AtomicU32::new(1);
static ERROR: AtomicU32 = AtomicU32::new(0);
static RX: AtomicU32 = AtomicU32::new(0);
static SPACE: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicU32 = AtomicU32::new(0);
static RX_BUSY: AtomicU32 = AtomicU32::new(0);
static MASK_WRITES: AtomicU32 = AtomicU32::new(0);
static MASK_MISMATCH: AtomicU32 = AtomicU32::new(0);
static RESETS: AtomicU32 = AtomicU32::new(0);
static POLL_TICK: AtomicU32 = AtomicU32::new(0);
static RESET_TICK: AtomicU32 = AtomicU32::new(0);
static IRQS: AtomicU32 = AtomicU32::new(0);
static READS: AtomicU32 = AtomicU32::new(0);
static RECEIVED: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU32 = AtomicU32::new(0);
static SENT: AtomicU32 = AtomicU32::new(0);
static PHASE: AtomicU32 = AtomicU32::new(0);
static BURSTS: AtomicU32 = AtomicU32::new(0);

pub(super) fn read(address: u32) -> u32 {
    if address == 0x4001_d188 {
        return PC.load(Relaxed);
    }
    if GATE.load(Relaxed) & 4 == 0 {
        fail(53)
    }
    match address {
        0x4001_500c if LAG.load(Relaxed) != 0 => {
            LAG.fetch_sub(1, Relaxed);
            LAG_READS.fetch_add(1, Relaxed);
            0
        }
        0x4001_500c => LCR.load(Relaxed),
        0x4001_5000 if LCR.load(Relaxed) == 128 => DLL.load(Relaxed),
        0x4001_5004 if LCR.load(Relaxed) == 128 => 0,
        0x4001_5004 => IER.load(Relaxed) | MASK_MISMATCH.swap(0, Relaxed),
        0x4001_5008 => {
            let exception: u32;
            // SAFETY: read-only exception number, including the 16 core slots.
            unsafe { asm!("mrs {}, IPSR", out(reg)exception, options(nostack)) }
            if exception != 45 {
                fail(53)
            }
            IRQS.fetch_add(1, Relaxed);
            ID.swap(1, Relaxed) | 0xc0
        }
        0x4001_5014 => {
            ERROR.swap(0, Relaxed)
                | u32::from(RX.load(Relaxed) != 0)
                | if BUSY.load(Relaxed) != 0 { 0x20 } else { 0x60 }
        }
        0x4001_5000 if RX.load(Relaxed) != 0 => {
            let remaining = RX.fetch_sub(1, Relaxed);
            let index = READS.fetch_add(1, Relaxed);
            if fault() == 104 {
                index + 1
            } else if remaining == 1 {
                0xd2
            } else {
                0xd1
            }
        }
        0x4001_507c => (SPACE.load(Relaxed) << 1) | BUSY.load(Relaxed) | RX_BUSY.load(Relaxed),
        0x4001_5098 => FIFO.load(Relaxed),
        _ => fail(53),
    }
}

pub(super) fn write(address: u32, v: u32) {
    if address == 0x4001_d188 {
        if !matches!(v, OLD_PC | ACTIVE_PC) {
            fail(53)
        }
        if fault() != 89 && !(matches!(fault(), 91 | 109) && v == OLD_PC) {
            PC.store(v, Relaxed);
        }
        return;
    }
    if GATE.load(Relaxed) & 4 == 0 || PC.load(Relaxed) != ACTIVE_PC {
        fail(53)
    }
    match address {
        0x4001_f00c if v == 4 => {
            RESETS.fetch_add(1, Relaxed);
            RESET_TICK.store(POLL_TICK.load(Relaxed), Relaxed);
            for r in [
                &LCR, &DLL, &IER, &FIFO, &ERROR, &RX, &BUSY, &RX_BUSY, &SPACE,
            ] {
                r.store(0, Relaxed);
            }
            ID.store(1, Relaxed);
        }
        0x4001_500c if v == 128 && fault() == 92 => {}
        0x4001_500c => {
            if v == 128 && fault() == 93 {
                LAG.store(31, Relaxed);
            }
            LCR.store(v, Relaxed);
        }
        0x4001_5000 if LCR.load(Relaxed) == 128 && LAG.load(Relaxed) == 0 => {
            if !matches!(fault(), 90 | 91) {
                DLL.store(v, Relaxed);
            }
        }
        0x4001_5004 if LCR.load(Relaxed) == 128 && v == 0 && LAG.load(Relaxed) == 0 => {}
        0x4001_5004 if LCR.load(Relaxed) == 3 => {
            // Observe the first rearm after a recovery reset independently
            // of the driver's timer. No kernel calls inside the port lock.
            if v != 0
                && IER.load(Relaxed) == 0
                && RESETS.load(Relaxed) == 2
                && POLL_TICK
                    .load(Relaxed)
                    .wrapping_sub(RESET_TICK.load(Relaxed))
                    < 2
            {
                fail(53)
            }
            // A single inconsistent read on recovery. Count normal IER
            // masks, never the banked DLH alias at this address.
            if fault() == 110
                && RESETS.load(Relaxed) == 2
                && v == 0
                && MASK_WRITES.fetch_add(1, Relaxed) == 0
            {
                MASK_MISMATCH.store(1, Relaxed);
            }
            if !(fault() == 100 && v == 0 && IER.load(Relaxed) != 0) {
                IER.store(v, Relaxed);
            }
        }
        0x4001_5008 if v == 7 => {
            if fault() == 109 {
                ERROR.store(0x18, Relaxed);
            }
            if !(fault() == 98 && RESETS.load(Relaxed) == 2) {
                FIFO.store(1, Relaxed);
            }
        }
        0x4001_5000 if LCR.load(Relaxed) == 3 && SPACE.swap(0, Relaxed) == 1 => {
            BUSY.store(1, Relaxed);
            WRITES.fetch_add(1, Relaxed);
            SENT.store(SENT.load(Relaxed) << 8 | v, Relaxed);
        }
        _ => fail(53),
    }
}

fn enabled() -> u32 {
    // SAFETY: read-only first NVIC enable bank on MPS2.
    unsafe { (0xe000_e100 as *const u32).read_volatile() & BIT }
}

fn request(id: u32) {
    ID.store(id, Relaxed);
    // SAFETY: software pend IRQ29 only, simulator thread mode.
    unsafe {
        (0xe000_e200 as *mut u32).write_volatile(BIT);
        asm!("dsb", "isb", options(nostack));
    }
}

pub(in super::super) fn on_enable() {
    match (fault(), RESETS.load(Relaxed)) {
        (101, _) | (107, 2) => PORT.disable(),
        (102, 1) => {
            ERROR.store(8, Relaxed);
            request(6);
        }
        _ => {}
    }
}

fn pend(id: u32) {
    let prior = IRQS.load(Relaxed);
    if enabled() == 0
        || DLL.load(Relaxed) != 13
        || IER.load(Relaxed) != if matches!(id, 2 | 12) { 7 } else { 5 }
    {
        fail(53)
    }
    request(id);
    if IRQS.load(Relaxed) != prior + 1 {
        fail(53)
    }
}

fn submit(bytes: &[u8]) {
    if PORT.with_port(|p| p.enqueue(&mut Bus, bytes)) != Some(Ok(())) {
        fail(53)
    }
}

pub(super) fn before_wait() {
    let phase = PHASE.fetch_add(1, Relaxed);
    let case = fault();
    let inject = matches!(case, 94..=100 | 102 | 103 | 105..=108 | 110);
    if phase == 0 && inject || phase == 1 && case == 99 {
        match case {
            102 => {} // Already pending at enable.
            105 => request(2),
            95 => {
                for _ in 0..5 {
                    RX.store(16, Relaxed);
                    pend(4);
                }
            }
            96 => {
                submit(&[0xab]);
                pend(2);
            }
            97 => {
                submit(&[0xab, 0xcd]);
                SPACE.store(1, Relaxed);
                pend(2);
                if PORT.with_port(|p| p.expire_tx(&mut Bus)) != Some(Err(Error::TxTimeout)) {
                    fail(53)
                }
                PORT.disable();
                PORT.note(Error::TxTimeout);
            }
            _ => {
                RX.store(1, Relaxed);
                ERROR.store(8, Relaxed);
                pend(6);
                if case == 106 {
                    PC.fetch_xor(1 << 30, Relaxed);
                }
            }
        }
        if enabled() != 0 || IER.load(Relaxed) != if case == 100 { 5 } else { 0 } {
            fail(53)
        }
    } else if phase == u32::from(inject) && !matches!(case, 5 | 104) {
        pend(1);
        submit(&[0x81, 0xfe]);
        super::interleave(&SPACE, &RX, pend);
        if PORT.with_port(|p| p.tx_idle(&mut Bus)) != Some(Ok(false)) {
            fail(53)
        }
        BUSY.store(0, Relaxed);
        if PORT.with_port(|p| p.tx_idle(&mut Bus)) != Some(Ok(true)) {
            fail(53)
        }
    }
}

pub(in super::super) fn timed_input(elapsed: u32) {
    POLL_TICK.store(elapsed, Relaxed);
    if PHASE.load(Relaxed) != 1 {
        return;
    }
    // Inject at the end of the quiet interval, relative to the actual
    // recovery reset, so an early rearm cannot observe this fault in time.
    if RESETS.load(Relaxed) == 2 && elapsed.wrapping_sub(RESET_TICK.load(Relaxed)) >= 2 {
        match fault() {
            103 => RX.store(1, Relaxed),
            // Start bit seen, RBR still empty and the transmitter idle.
            108 => RX_BUSY.store(1, Relaxed),
            _ => {}
        }
    }
    if fault() == 104 {
        // Exercise several wraps, with a short last burst. Do not let a
        // delayed consumer hide missed ticks by reducing the offered load.
        while BURSTS.load(Relaxed) < elapsed.min(21) {
            let burst = BURSTS.fetch_add(1, Relaxed);
            RX.store(if burst == 20 { 4 } else { 12 }, Relaxed);
            pend(4);
        }
    }
}

pub(in super::super) fn observe(bytes: &[u8]) {
    let start = uart2::UART2_RX_BYTES
        .load(Relaxed)
        .wrapping_sub(bytes.len() as u32);
    for (i, &byte) in bytes.iter().enumerate() {
        if fault() == 104 && u32::from(byte) != start + i as u32 + 1 {
            fail(53)
        }
        RECEIVED.store(RECEIVED.load(Relaxed) << 8 | u32::from(byte), Relaxed);
    }
}

pub(super) fn report() {
    super::ledger(&[
        RESETS.load(Relaxed),
        IRQS.load(Relaxed),
        IER.load(Relaxed),
        enabled(),
        PC.load(Relaxed),
        GATE.load(Relaxed) & 4,
        READS.load(Relaxed),
        uart2::UART2_RX_BYTES.load(Relaxed),
        RECEIVED.load(Relaxed),
        WRITES.load(Relaxed),
        SENT.load(Relaxed),
        uart2::UART2_FIRST.load(Relaxed),
        uart2::UART2_RECOVERIES.load(Relaxed),
        optional::CLEANUP.load(Relaxed),
        RX.load(Relaxed),
        LAG_READS.load(Relaxed),
        RX_BUSY.load(Relaxed),
        MASK_WRITES.load(Relaxed),
        super::PORT_STOPS.load(Relaxed),
        fault(),
    ]);
}
