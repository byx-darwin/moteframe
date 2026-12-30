//! QEMU only: exercise the reference startup, scheduler and NVIC IRQ9.
//! CMSDK Timer1 replaces TIMM0. Other APB registers use deterministic shadows.
use super::{AtomicU32, Register as R, Registers, Relaxed, asm};
#[cfg(any(
    feature = "i2c",
    feature = "spi",
    feature = "pwm",
    feature = "watchdog",
    feature = "adc"
))]
#[path = "optional_replay.rs"]
mod extra;
#[cfg(feature = "uart1")]
#[path = "uart1_replay.rs"]
pub(super) mod serial;
#[cfg(feature = "uart2")]
#[path = "uart2_replay.rs"]
pub(super) mod serial2;

pub(super) struct Bus;
#[unsafe(no_mangle)]
static REPLAY_CASE: AtomicU32 = AtomicU32::new(0x1902_1000);
static GATE: AtomicU32 = AtomicU32::new(0);
static ALT: AtomicU32 = AtomicU32::new(u32::MAX);
static LINE: AtomicU32 = AtomicU32::new(0);
static DIV: AtomicU32 = AtomicU32::new(0);
static PERIOD: AtomicU32 = AtomicU32::new(0);
static MODE: AtomicU32 = AtomicU32::new(0);
static TX: AtomicU32 = AtomicU32::new(0);
static ACK: AtomicU32 = AtomicU32::new(0);

// Keep the standalone UART observations separate from M4's rollback counters.
const UART_ONLY: bool = !super::OPTIONAL;
static MARKERS: AtomicU32 = AtomicU32::new(0);
static WAITS: AtomicU32 = AtomicU32::new(0);
static RBR_READS: AtomicU32 = AtomicU32::new(0);
static RX_SAMPLES: AtomicU32 = AtomicU32::new(0);

fn line_status() -> u32 {
    let waiting = WAITS.load(Relaxed);
    match fault() {
        2 => 0,    // Busy before submission.
        5 => 0x42, // Persistent overrun, TEMT set.
        7 if TX.load(Relaxed) != 0 => 0,
        35 | 43 if RBR_READS.load(Relaxed) == 0 => 0x59, // Break + framing + DR until drained.
        36 | 43 if waiting == 1 && RX_SAMPLES.fetch_add(1, Relaxed) == 0 => 0x42,
        37 if waiting == 2 => 0x42, // No grace period after the first beat.
        38 if MARKERS.load(Relaxed) != 0 => 0, // Uncertain marker.
        39 if waiting != 0 => 0,    // First dot not submitted.
        42 if RBR_READS.load(Relaxed) == 0 => 0x41, // Valid incoming byte.
        _ => 0x40,
    }
}

#[inline(never)]
pub(super) fn fault() -> u32 {
    REPLAY_CASE.load(Relaxed) & 255
}

const TIMER: usize = 0x4000_1000;
impl Registers for Bus {
    #[cfg(any(feature = "spi", feature = "pwm"))]
    fn write_output(&mut self, register: R, value: u32) {
        super::optional::switching(value);
        self.write(register, value);
    }

    fn read(&mut self, reg: R) -> u32 {
        match reg {
            R::CoreCount if fault() == 1 => 0,
            #[cfg(feature = "uart1-rx-diag")]
            R::CoreCount if fault() == 74 && PERIOD.load(Relaxed) != 0 => 0,
            R::CoreCount => 25_000,
            R::BusCount if fault() == 6 => 6_000,
            #[cfg(feature = "uart1-rx-diag")]
            R::BusCount if fault() == 82 && PERIOD.load(Relaxed) != 0 => 1_000,
            R::BusCount => 24_000,
            R::Gate => GATE.load(Relaxed),
            #[cfg(feature = "uart1-rx-hex")]
            R::Direction(super::hw::Port::D) | R::Pull(super::hw::Port::D) => {
                serial::read(reg.address())
            }
            #[cfg(feature = "uart2")]
            R::Alt(super::hw::Port::C) => serial2::read(reg.address()),
            #[cfg(feature = "uart2")]
            R::Extra(_) if (0x4001_5000..0x4001_5100).contains(&reg.address()) => {
                serial2::read(reg.address())
            }
            #[cfg(feature = "uart1")]
            R::Alt(super::hw::Port::D) => serial::read(reg.address()),
            #[cfg(feature = "uart1")]
            R::Extra(_) if (0x4001_7000..0x4001_7100).contains(&reg.address()) => {
                serial::read(reg.address())
            }
            #[cfg(any(
                feature = "i2c",
                feature = "spi",
                feature = "pwm",
                feature = "watchdog",
                feature = "adc"
            ))]
            R::Extra(_)
            | R::Alt(super::hw::Port::B)
            | R::Data(_)
            | R::Direction(_)
            | R::Pull(_) => extra::read(reg.address()),
            R::Alt(_) => ALT.load(Relaxed),
            R::Line => LINE.load(Relaxed),
            R::UartData if LINE.load(Relaxed) & 0x80 != 0 => DIV.load(Relaxed),
            R::UartData if UART_ONLY => {
                RBR_READS.fetch_add(1, Relaxed);
                0xa5
            }
            R::UartHigh => 0,
            R::Status if UART_ONLY => line_status(),
            #[cfg(feature = "uart1-rx-hex")]
            R::Status if fault() == 64 && MARKERS.load(Relaxed) > 1 => 0,
            R::Status if fault() == 7 && TX.load(Relaxed) != 0 => 0,
            R::Status if fault() == 2 => 0,
            R::Status if matches!(fault(), 5 | 56 | 60) => 0x42,
            R::Status => 0x40,
            R::Load if (UART_ONLY || cfg!(feature = "uart1-rx-diag")) && fault() == 41 => 0,
            R::Load => PERIOD.load(Relaxed),
            R::Control => MODE.load(Relaxed),
            R::Pending => {
                // SAFETY: MPS2 Timer1 interrupt status, only IRQ9 reads it.
                unsafe { ((TIMER + 12) as *const u32).read_volatile() }
            }
            R::Eoi => {
                let pending = self.read(R::Pending) & 1 != 0;
                if fault() != 8 {
                    // SAFETY: Timer1 interrupt clear, write one to acknowledge.
                    unsafe {
                        ((TIMER + 12) as *mut u32).write_volatile(1);
                    }
                }
                if pending && self.read(R::Pending) & 1 == 0 {
                    let previous = ACK.fetch_add(1, Relaxed);
                    if fault() == 9 && previous == 1 {
                        // SAFETY: suppress the third event in this simulation.
                        unsafe { (TIMER as *mut u32).write_volatile(0) }
                    }
                }
                0
            }
            _ => super::fail(21),
        }
    }
    fn write(&mut self, reg: R, v: u32) {
        #[cfg(all(feature = "pwm", feature = "watchdog"))]
        if SHUTDOWNS.load(Relaxed) > 1 {
            super::fail(38);
        }
        match reg {
            #[cfg(feature = "uart1-rx-diag")]
            R::Gate if fault() == 66 => GATE.store(v | 2, Relaxed),
            #[cfg(feature = "uart1-rx-diag")]
            R::Gate if fault() == 71 => GATE.store(v & !2, Relaxed),
            #[cfg(feature = "uart2")]
            R::Gate if fault() == 88 => GATE.store(v & !4, Relaxed),
            R::Gate => GATE.store(v, Relaxed),
            R::Reset if v == 0x20_0001 => {}
            #[cfg(feature = "uart1-rx-hex")]
            R::Direction(super::hw::Port::D) | R::Pull(super::hw::Port::D) => {
                serial::write(reg.address(), v)
            }
            #[cfg(feature = "uart2")]
            R::Alt(super::hw::Port::C) => serial2::write(reg.address(), v),
            #[cfg(feature = "uart2")]
            R::Reset if v == 4 => serial2::write(reg.address(), v),
            #[cfg(feature = "uart2")]
            R::Extra(_) if (0x4001_5000..0x4001_5100).contains(&reg.address()) => {
                serial2::write(reg.address(), v)
            }
            #[cfg(feature = "uart1")]
            R::Alt(super::hw::Port::D) => serial::write(reg.address(), v),
            #[cfg(feature = "uart1")]
            R::Reset if v == 2 => serial::write(reg.address(), v),
            #[cfg(feature = "uart1")]
            R::Extra(_) if (0x4001_7000..0x4001_7100).contains(&reg.address()) => {
                serial::write(reg.address(), v)
            }
            #[cfg(any(
                feature = "i2c",
                feature = "spi",
                feature = "pwm",
                feature = "watchdog",
                feature = "adc"
            ))]
            R::Extra(_)
            | R::Reset
            | R::Alt(super::hw::Port::B)
            | R::SetReset(_)
            | R::Direction(_)
            | R::Pull(_) => extra::write(reg.address(), v),
            R::Alt(_) if fault() == 4 || (fault() == 23 && v & 0x300 == 0x100) => {}
            R::Alt(_) => ALT.store(v, Relaxed),
            R::Line => LINE.store(v, Relaxed),
            R::UartData if LINE.load(Relaxed) == 0x80 => DIV.store(v, Relaxed),
            #[cfg(feature = "uart1-rx-hex")]
            R::UartData => {
                if LINE.load(Relaxed) != 3 || v > 255 {
                    super::fail(48)
                }
                #[cfg(feature = "uart1-rx-diag")]
                if MARKERS.load(Relaxed) < 3
                    && (PERIOD.load(Relaxed) != 0 || ALT.load(Relaxed) & 15 != 0)
                {
                    super::fail(48)
                }
                if v == u32::from(b'.') {
                    TX.fetch_add(1, Relaxed);
                }
                MARKERS.fetch_add(1, Relaxed);
                serial::console(v as u8);
            }
            R::UartHigh if v == 0 => {}
            #[cfg(not(feature = "uart1-rx-hex"))]
            R::UartData if UART_ONLY && v == 0x55 => {
                if LINE.load(Relaxed) != 3
                    || ALT.load(Relaxed) & 15 != 0
                    || PERIOD.load(Relaxed) != 0
                    || WAITS.load(Relaxed) != 0
                    || MARKERS.fetch_add(1, Relaxed) != 0
                {
                    super::fail(21);
                }
            }
            #[cfg(not(feature = "uart1-rx-hex"))]
            R::UartData if v == 46 => {
                if UART_ONLY && WAITS.load(Relaxed) != TX.load(Relaxed) + 1 {
                    super::fail(21);
                }
                TX.fetch_add(1, Relaxed);
            }
            R::Load => PERIOD.store(v, Relaxed),
            R::Control => {
                MODE.store(v, Relaxed);
                // SAFETY: exclusively owned MPS2 Timer1, 25 MHz vs simulated 24 MHz PCLK.
                unsafe {
                    (TIMER as *mut u32).write_volatile(0);
                    if v == 3 && fault() != 3 {
                        // The CMSDK shadow counts through zero. An extra APB
                        // cycle per period shifts IRQ9 across the SysTick
                        // boundary in a long replay. Leave TIMM0 unchanged.
                        ((TIMER + 8) as *mut u32)
                            .write_volatile(PERIOD.load(Relaxed) / 24 * 25 - 1);
                        (TIMER as *mut u32).write_volatile(9);
                    }
                }
            }
            _ => super::fail(21),
        }
    }
}

#[cfg(all(feature = "pwm", feature = "watchdog"))]
#[unsafe(no_mangle)]
pub(super) static SHUTDOWNS: AtomicU32 = AtomicU32::new(0);

// Use the same interleaving, but keep the banks, IRQ checks and data independent.
#[cfg(any(feature = "uart1", feature = "uart2"))]
fn interleave(space: &AtomicU32, rx: &AtomicU32, pend: impl Fn(u32)) {
    space.store(1, Relaxed);
    pend(2);
    rx.store(2, Relaxed);
    pend(12);
    space.store(1, Relaxed);
    pend(2);
}

#[cfg(feature = "uart2")]
static PORT_STOPS: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "uart2")]
pub(super) fn port_shutdown(irq: u32) {
    // Only the terminal path writes this trace, with interrupts masked.
    // Observe the ports that still own resources, including failed rollbacks.
    #[cfg(all(feature = "pwm", feature = "watchdog"))]
    if SHUTDOWNS.load(Relaxed) != 1 {
        super::fail(53);
    }
    let prior = PORT_STOPS.load(Relaxed);
    if prior > 0xff {
        super::fail(53);
    }
    PORT_STOPS.store((prior << 8) | irq, Relaxed);
}

pub(super) fn before_wait() {
    #[cfg(feature = "uart1")]
    serial::before_wait();
    #[cfg(feature = "uart2")]
    serial2::before_wait();
    if UART_ONLY {
        WAITS.fetch_add(1, Relaxed);
    }
    if fault() == 10 {
        // SAFETY: stop the simulator tick to exercise the independent IRQ guard.
        unsafe { (0xe000_e010 as *mut u32).write_volatile(0) }
    }
}

pub(super) fn checkpoint() {
    let beats = if cfg!(feature = "uart1-rx-diag") && fault() == 79 {
        if ACK.load(Relaxed) < 30 {
            return;
        }
        30
    } else {
        3
    };
    // A rejected receiver may have restored the gate or left a pre-existing
    // owner alone. The host also checks this bit in the independent ledger.
    let uart1_clock = cfg!(feature = "uart1")
        && !(cfg!(feature = "uart1-rx-diag")
            && matches!(fault(), 44 | 45 | 63 | 67..=79 | 82 | 85 | 86));
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    ))]
    extra::check();
    if TX.load(Relaxed) != beats
        || DIV.load(Relaxed) != 13
        || LINE.load(Relaxed) != 3
        || ALT.load(Relaxed)
            != if cfg!(feature = "pwm") {
                0xffff_fef0
            } else {
                0xffff_fff0
            }
        || GATE.load(Relaxed)
            != 0x30_0001
                | (u32::from(uart1_clock) << 1)
                | (u32::from(cfg!(feature = "uart2")) << 2)
                | (u32::from(cfg!(feature = "i2c")) << 18)
                | (u32::from(cfg!(feature = "spi")) << 8)
                | (u32::from(cfg!(feature = "adc")) << 30)
        || PERIOD.load(Relaxed) != 2_400_000
        || ACK.load(Relaxed) != beats
    {
        super::fail(21);
    }
    exit(0)
}

pub(super) fn exit(code: u32) -> ! {
    #[cfg(feature = "uart1")]
    serial::report();
    #[cfg(feature = "uart2")]
    serial2::report();
    if UART_ONLY {
        // The host compares actual THR and RBR accesses, even on terminal errors.
        let mut line = *b"UART 0 0 0 0 00\n\0";
        for (index, count) in [
            MARKERS.load(Relaxed),
            TX.load(Relaxed),
            RBR_READS.load(Relaxed),
            super::RX_COUNT.load(Relaxed),
        ]
        .into_iter()
        .enumerate()
        {
            line[5 + index * 2] += count.min(9) as u8;
        }
        let error = super::BOOT_RX_ERROR.load(Relaxed) as usize;
        line[13] = b"0123456789abcdef"[(error >> 4) & 15];
        line[14] = b"0123456789abcdef"[error & 15];
        // SAFETY: QEMU consumes this live NUL-terminated buffer synchronously.
        unsafe {
            asm!("bkpt #0xab",inout("r0")4u32=>_,inout("r1")line.as_ptr()=>_,options(nostack));
        }
    }
    // A completed console run can still have a rejected UART1. Verify that
    // telemetry preserved that failure instead of publishing a ready event.
    #[cfg(any(feature = "diagnostics", feature = "logging"))]
    let boot_code = if cfg!(feature = "uart1-rx-diag")
        && code == 0
        && matches!(fault(), 44 | 45 | 54 | 63 | 66..=80 | 82 | 85 | 86)
    {
        44
    } else {
        code
    };
    #[cfg(feature = "diagnostics")]
    let code = {
        let report = moteframe_services::BOOT.snapshot();
        if report.first != boot_code || (boot_code == 0 && report.stage != 2) {
            41
        } else {
            code
        }
    };
    #[cfg(feature = "logging")]
    let code = {
        use moteframe_services::logging::Level;
        let expected = if boot_code == 0 {
            (Level::Info, 0, 2)
        } else {
            (Level::Error, 0, boot_code as u16)
        };
        if moteframe_services::BOOT.recent(0) != Some(expected) {
            42
        } else {
            code
        }
    };
    #[cfg(feature = "resources")]
    let code = if fault() == 40 && (GATE.load(Relaxed) != 0 || TX.load(Relaxed) != 0) {
        43
    } else {
        code
    };
    #[cfg(all(feature = "pwm", feature = "watchdog"))]
    if (11..=34).contains(&fault()) {
        extra::report();
    }
    let mut message = *b"REF 00\n\0";
    message[4] += (code / 10) as u8;
    message[5] += (code % 10) as u8;
    // SAFETY: QEMU-only semihosting, live NUL-terminated storage until SYS_WRITE0 returns.
    unsafe {
        asm!("bkpt #0xab",inout("r0")4u32=>_,inout("r1")message.as_ptr()=>_,options(nostack));
        asm!("bkpt #0xab",in("r0")0x18u32,in("r1")if code==0{0x20026u32}else{0x20023u32},options(noreturn));
    }
}

#[cfg(any(feature = "uart1", feature = "uart2"))]
fn ledger(words: &[u32]) {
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
