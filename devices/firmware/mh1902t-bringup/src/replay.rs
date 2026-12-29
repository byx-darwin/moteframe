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
            R::CoreCount => 25_000,
            R::BusCount if fault() == 6 => 6_000,
            R::BusCount => 24_000,
            R::Gate => GATE.load(Relaxed),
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
            R::UartData => DIV.load(Relaxed),
            R::UartHigh => 0,
            R::Status if fault() == 7 && TX.load(Relaxed) != 0 => 0,
            R::Status if fault() == 2 => 0,
            R::Status if fault() == 5 => 0x42,
            R::Status => 0x40,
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
            R::Gate => GATE.store(v, Relaxed),
            R::Reset if v == 0x20_0001 => {}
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
            R::UartHigh if v == 0 => {}
            R::UartData if v == 46 => {
                TX.fetch_add(1, Relaxed);
            }
            R::Load => PERIOD.store(v, Relaxed),
            R::Control => {
                MODE.store(v, Relaxed);
                // SAFETY: exclusively owned MPS2 Timer1, 25 MHz vs simulated 24 MHz PCLK.
                unsafe {
                    (TIMER as *mut u32).write_volatile(0);
                    if v == 3 && fault() != 3 {
                        ((TIMER + 8) as *mut u32).write_volatile(PERIOD.load(Relaxed) / 24 * 25);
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
pub(super) fn before_wait() {
    if fault() == 10 {
        // SAFETY: stop the simulator tick to exercise the independent IRQ guard.
        unsafe { (0xe000_e010 as *mut u32).write_volatile(0) }
    }
}

pub(super) fn done() -> ! {
    #[cfg(any(
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc"
    ))]
    extra::check();
    if TX.load(Relaxed) != 3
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
                | (u32::from(cfg!(feature = "i2c")) << 18)
                | (u32::from(cfg!(feature = "spi")) << 8)
                | (u32::from(cfg!(feature = "adc")) << 30)
        || PERIOD.load(Relaxed) != 2_400_000
        || ACK.load(Relaxed) != 3
    {
        super::fail(21);
    }
    exit(0)
}

pub(super) fn exit(code: u32) -> ! {
    #[cfg(feature = "diagnostics")]
    let code = {
        let report = moteframe_services::BOOT.snapshot();
        if report.first != code || (code == 0 && report.stage != 2) {
            41
        } else {
            code
        }
    };
    #[cfg(feature = "logging")]
    let code = {
        use moteframe_services::logging::Level;
        let expected = if code == 0 {
            (Level::Info, 0, 2)
        } else {
            (Level::Error, 0, code as u16)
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
