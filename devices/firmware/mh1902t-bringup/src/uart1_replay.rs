//! QEMU-only UART1 register bank. Use NVIC, never call the handler directly.
use super::super::{fail, optional, uart1};
use super::{AtomicU32, Bus, Relaxed, asm, fault};
use mh1902t_chip::peripherals::uart1::Error;

static ALT: AtomicU32 = AtomicU32::new(u32::MAX);
static LINE: AtomicU32 = AtomicU32::new(0);
static IER: AtomicU32 = AtomicU32::new(0);
static ID: AtomicU32 = AtomicU32::new(1);
static ERRORS: AtomicU32 = AtomicU32::new(0);
static FIFO: AtomicU32 = AtomicU32::new(0);
static DLL: AtomicU32 = AtomicU32::new(0);
static RX: AtomicU32 = AtomicU32::new(0);
static READS: AtomicU32 = AtomicU32::new(0);
static RECEIVED: AtomicU32 = AtomicU32::new(0);
static SENT: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU32 = AtomicU32::new(0);
static SPACE: AtomicU32 = AtomicU32::new(0);
static BUSY: AtomicU32 = AtomicU32::new(0);
static RESETS: AtomicU32 = AtomicU32::new(0);
// Synthetic APB timing faults. No real MH1902T timing is assumed.
static SETUP_READS: AtomicU32 = AtomicU32::new(0);
static LINE_LAG: AtomicU32 = AtomicU32::new(0);
static INTERRUPTS: AtomicU32 = AtomicU32::new(0);
static PHASE: AtomicU32 = AtomicU32::new(0);
static BURSTS: AtomicU32 = AtomicU32::new(0);
static SAMPLE_INDEX: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "uart1-rx-hex")]
static DIRECTION: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "uart1-rx-hex")]
static PULL: AtomicU32 = AtomicU32::new(u32::MAX);
const SAMPLE: [u8; 9] = [0, 0x2e, 0x55, 0x80, 0xa5, 0xff, 13, 10, 1];

pub(super) fn read(a: u32) -> u32 {
    match a {
        #[cfg(feature = "uart1-rx-diag")]
        0x4001_d038 if fault() == 78 && ALT.load(Relaxed) == 0xffff_f4ff => 0,
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d038 => DIRECTION.load(Relaxed),
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d03c => PULL.load(Relaxed),
        0x4001_d18c => ALT.load(Relaxed),
        0x4001_700c if fault() == 86 => 128, // Stale bank even after reset.
        0x4001_700c if LINE_LAG.load(Relaxed) != 0 => {
            LINE_LAG.fetch_sub(1, Relaxed);
            0
        }
        0x4001_700c => LINE.load(Relaxed),
        0x4001_7000 if LINE.load(Relaxed) == 128 => DLL.load(Relaxed),
        0x4001_7004 if LINE.load(Relaxed) == 128 => 0,
        0x4001_7004 if fault() == 77 => 1,
        0x4001_7004 => IER.load(Relaxed),
        0x4001_7008 => {
            let exception: u32;
            // SAFETY: read-only IPSR verifies entry through vector 16 + 6.
            unsafe {
                asm!("mrs {}, IPSR",out(reg)exception,options(nostack));
            }
            if exception != 22 {
                fail(48)
            }
            INTERRUPTS.fetch_add(1, Relaxed);
            ID.swap(1, Relaxed) | 0xc0
        }
        0x4001_7014 => {
            ERRORS.swap(0, Relaxed)
                | u32::from(RX.load(Relaxed) > 0)
                | if BUSY.load(Relaxed) == 0 { 0x60 } else { 0x20 }
        }
        0x4001_7000 if RX.load(Relaxed) != 0 => {
            RX.fetch_sub(1, Relaxed);
            READS.fetch_add(1, Relaxed);
            if fault() == 53 {
                READS.load(Relaxed)
            } else if cfg!(feature = "uart1-rx-hex") && (fault() != 62 || PHASE.load(Relaxed) > 1) {
                let index = SAMPLE_INDEX.fetch_add(1, Relaxed) as usize;
                u32::from(*SAMPLE.get(index).unwrap_or_else(|| fail(48)))
            } else if RX.load(Relaxed) == 0 {
                0x32
            } else {
                0x31
            }
        }
        // One false idle sample followed by permanent or transient BUSY.
        0x4001_707c if matches!(fault(), 83 | 85 | 87) => {
            let sample = SETUP_READS.fetch_add(1, Relaxed);
            u32::from(sample != 0 && (fault() == 85 || sample < 6))
        }
        0x4001_707c => SPACE.load(Relaxed) << 1,
        0x4001_7098 => FIFO.load(Relaxed),
        _ => fail(48),
    }
}

pub(super) fn write(a: u32, v: u32) {
    #[cfg(feature = "uart1-rx-diag")]
    if super::MARKERS.load(Relaxed) < 12 {
        // The full "U0 T0 RT U1 " prefix must precede any UART1/PD writes.
        fail(48)
    }
    match a {
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d038 if fault() == 63 => {}
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d038 if v == 0x20 => DIRECTION.store(v, Relaxed),
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d03c if v == 0xffff_ffdf => PULL.store(v, Relaxed),
        #[cfg(feature = "uart1-rx-hex")]
        0x4001_d18c if v & 0xc00 != 0x400 || DIRECTION.load(Relaxed) != 0x20 => fail(48),
        0x4001_f00c if v == 2 => {
            RESETS.fetch_add(1, Relaxed);
            SETUP_READS.store(0, Relaxed);
            for r in [&LINE, &IER, &ERRORS, &FIFO, &DLL, &RX, &BUSY] {
                r.store(0, Relaxed);
            }
            ID.store(1, Relaxed);
        }
        0x4001_d18c if fault() == 45 && RESETS.load(Relaxed) != 0 => {}
        0x4001_d18c if fault() == 70 && v == 0xffff_f4ff => {}
        0x4001_d18c => ALT.store(v, Relaxed),
        0x4001_700c if matches!(fault(), 85 | 86) => fail(48),
        0x4001_700c if matches!(fault(), 83 | 87) && SETUP_READS.load(Relaxed) < 7 => {}
        0x4001_700c if fault() == 84 && v == 128 => {
            LINE_LAG.store(3, Relaxed);
            LINE.store(v, Relaxed);
        }
        0x4001_700c if matches!((fault(), v), (72, 128) | (75, 0) | (76, 3)) => {}
        0x4001_700c => LINE.store(v, Relaxed),
        0x4001_7000 if LINE.load(Relaxed) == 128 => {
            if !matches!(fault(), 44 | 45) {
                DLL.store(v, Relaxed);
            }
        }
        0x4001_7004 if LINE.load(Relaxed) == 128 && v == 0 => {}
        0x4001_7000 if cfg!(feature = "uart1-rx-hex") => fail(48),
        0x4001_7004 if cfg!(feature = "uart1-rx-hex") && v & 2 != 0 => fail(48),
        0x4001_7004 if fault() == 73 && v == 5 => {}
        0x4001_7004 if v == 0 && IER.load(Relaxed) != 0 => match fault() {
            52 | 80 => {}
            56 => fail(3), // Nested exception while masking the port.
            60 => {
                // A byte arrives after the last idle check, at the IER write.
                RX.store(1, Relaxed);
                IER.store(0, Relaxed);
            }
            _ => IER.store(0, Relaxed),
        },
        0x4001_7004 if LINE.load(Relaxed) == 3 => IER.store(v, Relaxed),
        0x4001_7008 if fault() == 67 && v == 7 => {}
        0x4001_7008 if v == 7 => {
            match fault() {
                68 | 79 => ERRORS.store(0x18, Relaxed),
                69 => BUSY.store(1, Relaxed),
                _ => {}
            }
            if !(fault() == 50 && RESETS.load(Relaxed) > 1) {
                FIFO.store(1, Relaxed);
                if fault() == 58 && RESETS.load(Relaxed) > 1 {
                    RX.store(1, Relaxed);
                }
            }
        }
        0x4001_7000 if LINE.load(Relaxed) == 3 && SPACE.swap(0, Relaxed) == 1 => {
            BUSY.store(1, Relaxed);
            WRITES.fetch_add(1, Relaxed);
            SENT.store(SENT.load(Relaxed) << 8 | v, Relaxed);
        }
        _ => fail(48),
    }
}

fn enabled() -> u32 {
    // SAFETY: read-only NVIC enable state of interrupt 6.
    unsafe { (0xe000_e100 as *const u32).read_volatile() & 64 }
}

pub(in super::super) fn on_enable() {
    match fault() {
        54 | 80 => uart1::disable(),
        81 if RESETS.load(Relaxed) == 2 => uart1::disable(),
        55 if RESETS.load(Relaxed) == 1 => {
            // Interrupt pending between enabling IRQ6 and reading back ISER.
            ERRORS.store(8, Relaxed);
            request(6);
        }
        _ => {}
    }
}

fn request(id: u32) {
    ID.store(id, Relaxed);
    // SAFETY: simulator-only software pend of IRQ6 from thread mode.
    unsafe {
        (0xe000_e200 as *mut u32).write_volatile(64);
        asm!("dsb", "isb", options(nostack));
    }
}

fn pend(id: u32) {
    let prior = INTERRUPTS.load(Relaxed);
    // Timeout RX is deliberately interleaved between two TX empty interrupts.
    let expected = if !cfg!(feature = "uart1-rx-hex") && matches!(id, 2 | 12) {
        7
    } else {
        5
    };
    if enabled() == 0 || DLL.load(Relaxed) != 13 || IER.load(Relaxed) != expected {
        fail(48)
    }
    request(id);
    if INTERRUPTS.load(Relaxed) != prior + 1 {
        fail(48)
    }
}

fn submit(data: &[u8]) {
    if uart1::with_port(|p| p.enqueue(&mut Bus, data)) != Some(Ok(())) {
        fail(48)
    }
}

pub(super) fn before_wait() {
    let phase = PHASE.fetch_add(1, Relaxed);
    let case = fault();
    if cfg!(feature = "uart1-rx-hex") {
        match (case, phase) {
            (46 | 59 | 81 | 87, 0) | (51, 0 | 1) => {
                RX.store(1, Relaxed);
                ERRORS.store(8, Relaxed);
                pend(6);
            }
            (62, 0) => {
                for _ in 0..17 {
                    RX.store(16, Relaxed);
                    pend(4);
                }
            }
            (61 | 64 | 83 | 84, 0) | (46 | 62 | 87, 1) => {
                RX.store(5, Relaxed);
                pend(4);
                RX.store(4, Relaxed);
                pend(12);
            }
            _ => {}
        }
        return;
    }
    let inject = matches!(case, 46..=52 | 55 | 57..=59);
    if phase == 0 && inject || phase == 1 && case == 51 {
        match case {
            55 => {}          // The first IRQ was already pended at enable.
            57 => request(2), // Unexpected TX empty interrupt with no queued data.
            47 => {
                for _ in 0..5 {
                    RX.store(16, Relaxed);
                    pend(4);
                }
            }
            48 => {
                submit(&[0xaa]);
                pend(2);
            }
            49 => {
                submit(&[0xaa, 0xbb]);
                SPACE.store(1, Relaxed);
                pend(2);
                let result = uart1::with_port(|p| p.expire_tx(&mut Bus));
                if result != Some(Err(Error::TxTimeout)) {
                    fail(48)
                }
                uart1::disable();
                uart1::note(Error::TxTimeout);
            }
            _ => {
                RX.store(1, Relaxed);
                ERRORS.store(8, Relaxed);
                pend(6);
            }
        }
        if enabled() != 0 || IER.load(Relaxed) != if case == 52 { 5 } else { 0 } {
            fail(48)
        }
    } else if phase == u32::from(inject) && !matches!(case, 5 | 53 | 56 | 60) {
        // A stale NVIC pending bit is harmless after the UART reset.
        pend(1);
        submit(&[0x11, 0x22]);
        SPACE.store(1, Relaxed);
        pend(2);
        // The receive timeout interrupts a transfer before its second byte.
        RX.store(2, Relaxed);
        pend(12);
        SPACE.store(1, Relaxed);
        pend(2);
        if uart1::with_port(|p| p.tx_idle(&mut Bus)) != Some(Ok(false)) {
            fail(48)
        }
        BUSY.store(0, Relaxed);
        if uart1::with_port(|p| p.tx_idle(&mut Bus)) != Some(Ok(true)) {
            fail(48)
        }
    }
}

/// One 12-byte FIFO each simulated millisecond. Catch up on missed ticks
/// before servicing the consumer, so a heartbeat-only drain must overflow.
pub(in super::super) fn timed_input(elapsed: u32) {
    if fault() == 65 && PHASE.load(Relaxed) == 1 && elapsed == 98 {
        // Split a single burst across a heartbeat deadline.
        RX.store(SAMPLE.len() as u32, Relaxed);
        pend(4);
    }
    if fault() == 59 && PHASE.load(Relaxed) == 1 && elapsed == 2 {
        // A peer continues sending between a reset and the next idle check.
        RX.store(1, Relaxed);
    }
    if fault() == 53 && PHASE.load(Relaxed) == 1 {
        while BURSTS.load(Relaxed) < elapsed.min(10) {
            BURSTS.fetch_add(1, Relaxed);
            RX.store(12, Relaxed);
            pend(4);
        }
    }
}

pub(in super::super) fn observe(bytes: &[u8]) {
    let base = uart1::UART1_RX_BYTES
        .load(Relaxed)
        .wrapping_sub(bytes.len() as u32);
    for (i, &byte) in bytes.iter().enumerate() {
        if fault() == 53 && u32::from(byte) != base + i as u32 + 1 {
            fail(48)
        }
        RECEIVED.store(RECEIVED.load(Relaxed) << 8 | u32::from(byte), Relaxed);
    }
}

// Record actual UART0 THR writes byte-for-byte. Hex escaping keeps CR,
// LF and consecutive lines unambiguous in the host's line-oriented parser.
#[cfg(feature = "uart1-rx-hex")]
pub(super) fn console(value: u8) {
    let digits = b"0123456789abcdef";
    let pair = [
        digits[usize::from(value >> 4)],
        digits[usize::from(value & 15)],
        0,
    ];
    // SAFETY: simulator SYS_WRITE0 synchronously consumes the terminated pair.
    unsafe {
        asm!("bkpt #0xab",inout("r0")4u32=>_,inout("r1")pair.as_ptr()=>_,options(nostack));
    }
}

/// Emit observations independently of the exit code for check.py.
pub(super) fn report() {
    #[cfg(feature = "uart1-rx-hex")]
    // SAFETY: simulator SYS_WRITE0 terminates the trace before the ledger.
    unsafe {
        asm!("bkpt #0xab",inout("r0")4u32=>_,inout("r1")c"\n".as_ptr()=>_,options(nostack));
    }
    let words = [
        RESETS.load(Relaxed),
        INTERRUPTS.load(Relaxed),
        IER.load(Relaxed),
        enabled(),
        ALT.load(Relaxed),
        super::GATE.load(Relaxed) & 2,
        READS.load(Relaxed),
        uart1::UART1_RX_BYTES.load(Relaxed),
        RECEIVED.load(Relaxed),
        WRITES.load(Relaxed),
        SENT.load(Relaxed),
        uart1::UART1_FIRST.load(Relaxed),
        uart1::UART1_RECOVERIES.load(Relaxed),
        optional::CLEANUP.load(Relaxed),
        RX.load(Relaxed),
        #[cfg(feature = "uart1-rx-hex")]
        uart1::UART1_MONITOR_STOP.load(Relaxed),
    ];
    let mut text = [0u8; 10];
    for (index, &word) in words.iter().enumerate() {
        let mut value = word;
        for ch in text[..8].iter_mut().rev() {
            *ch = b"0123456789abcdef"[(value & 15) as usize];
            value >>= 4;
        }
        if index + 1 == words.len() {
            text[8] = b'\n';
        }
        // SAFETY: QEMU SYS_WRITE0 consumes the live, terminated slice synchronously.
        unsafe {
            asm!("bkpt #0xab",inout("r0")4u32=>_,inout("r1")text.as_ptr()=>_,options(nostack));
        }
    }
}
