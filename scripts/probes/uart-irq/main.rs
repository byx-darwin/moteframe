//! MPS2-AN385 only. Real NVIC exceptions, synthetic UART registers and peers.
#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    ffi::CStr,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
};
use mh1902t_chip::peripherals::{self as hw, Register as R, Registers, uart};
use mh1902t_uart_irq::{Error, Line, Port};

// SAFETY: the model owns this vector table, aligned RAM and all enabled IRQs.
// Reset initializes RAM and masks configurable exceptions before entry.
global_asm!(
    mh1902t_rt::startup!(""),
    entry = sym boot,
    timer0 = const 0,
    uart1 = const cfg!(feature = "uart1") as u32,
    uart2 = const cfg!(feature = "uart2") as u32,
);

fn exit(message: &'static CStr, success: bool) -> ! {
    // SAFETY: QEMU semihosting only. WRITE0 reads a static C string.
    // EXIT takes an integer reason and terminates the machine.
    unsafe {
        asm!("bkpt #0xab", inout("r0") 4_u32 => _, inout("r1") message.as_ptr() => _, options(nostack));
        asm!("bkpt #0xab", in("r0") 0x18_u32,
            in("r1") if success { 0x20026_u32 } else { 0x20023_u32 }, options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(c"FAIL UART contract\n", false)
}

macro_rules! trap {
    ($name:ident, $message:literal) => {
        // SAFETY: unique model handler. No unwinding, allocation or mutable RAM.
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> ! {
            exit($message, false)
        }
    };
}
trap!(Unexpected, c"FAIL exception\n");
trap!(HardFault, c"FAIL hard fault\n");

#[cfg(not(feature = "freertos"))]
mod bare {
    use super::*;
    trap!(Svc, c"FAIL Svc\n");
    trap!(PendSv, c"FAIL PendSv\n");
    trap!(SysTick, c"FAIL SysTick\n");
}

#[cfg(not(feature = "freertos"))]
extern "C" fn boot() -> ! {
    // SAFETY: Reset has initialized all storage and cleared pending IRQs.
    unsafe { asm!("cpsie i", "isb", options(nostack)) };
    exercise()
}

#[cfg(feature = "freertos")]
use kernel::boot;

#[cfg(feature = "freertos")]
mod kernel {
    use super::*;
    use core::ffi::c_void;
    use moteframe_runtime_freertos::{Scheduler, StaticTask, delay, ticks};

    trap!(KernelAssert, c"FAIL kernel\n");

    // SAFETY: the consumer's policy.c supplies this exact factory ABI.
    unsafe extern "C" {
        fn create_worker() -> *mut c_void;
    }
    // SAFETY: one permanent descriptor owns the C worker's stack and TCB.
    static WORKER: StaticTask = unsafe { StaticTask::new(create_worker) };

    pub(super) extern "C" fn boot() -> ! {
        // SAFETY: privileged, masked, single-core startup. The ARM_CM3 port
        // owns Svc, PendSv and SysTick. The policy supplies static idle storage.
        unsafe {
            let Ok(mut scheduler) = Scheduler::claim() else {
                exit(c"FAIL claim\n", false);
            };
            assert!(scheduler.create(&WORKER).is_ok());
            match scheduler.start() {
                Ok(never) => match never {},
                Err(_) => exit(c"FAIL scheduler\n", false),
            }
        }
    }

    // SAFETY: only worker entry in the C policy. It never returns.
    #[unsafe(no_mangle)]
    extern "C" fn worker(_: *mut c_void) -> ! {
        // SAFETY: running privileged worker outside any critical section.
        unsafe {
            let before = ticks();
            delay(3);
            assert!(ticks().wrapping_sub(before) == 3);
        }
        exercise()
    }

    // SAFETY: the sole idle hook. SysTick wakes the core while the worker sleeps.
    #[unsafe(no_mangle)]
    extern "C" fn vApplicationIdleHook() {
        // SAFETY: unmasked privileged thread on the QEMU model.
        unsafe { asm!("wfi", options(nostack)) };
    }
}

// The synthetic platform holds the shared GPIO gate throughout the run.
static GATE: AtomicU32 = AtomicU32::new(1 << 20);
const TEMT: u32 = 1 << 6;
const OVERRUN: u32 = 2;

struct Bank {
    base: u32,
    alt: AtomicU32,
    lcr: AtomicU32,
    dll: AtomicU32,
    ier: AtomicU32,
    cause: AtomicU32,
    status: AtomicU32,
    rx: AtomicU32,
    tx: AtomicU32,
    calls: AtomicU32,
}

impl Bank {
    const fn new(base: u32) -> Self {
        Self {
            base,
            alt: AtomicU32::new(0),
            lcr: AtomicU32::new(0),
            dll: AtomicU32::new(0),
            ier: AtomicU32::new(0),
            cause: AtomicU32::new(1),
            status: AtomicU32::new(TEMT),
            rx: AtomicU32::new(0),
            tx: AtomicU32::new(0),
            calls: AtomicU32::new(0),
        }
    }
}

// No address from Register::address is dereferenced. Model one byte per
// interrupt, including read-to-clear overrun and delayed physical TX idle.
struct Bus(&'static Bank);
impl Registers for Bus {
    fn read(&mut self, reg: R) -> u32 {
        let b = self.0;
        match reg {
            R::CoreCount => 25_000,
            R::BusCount => 18_432,
            R::Gate => GATE.load(SeqCst),
            R::Alt(_) => b.alt.load(SeqCst),
            R::Extra(_) => match reg.address() - b.base {
                0 if b.lcr.load(SeqCst) == 0x80 => b.dll.load(SeqCst),
                0 => {
                    b.status.fetch_and(!1, SeqCst);
                    b.rx.load(SeqCst)
                }
                4 => b.ier.load(SeqCst),
                8 => b.cause.swap(1, SeqCst),
                12 => b.lcr.load(SeqCst),
                20 => b.status.fetch_and(!OVERRUN, SeqCst),
                0x7c => 2,
                0x98 => 1,
                _ => panic!(),
            },
            _ => panic!(),
        }
    }

    fn write(&mut self, reg: R, value: u32) {
        let b = self.0;
        match reg {
            R::Gate => GATE.store(value, SeqCst),
            R::Reset => {}
            R::Alt(_) => b.alt.store(value, SeqCst),
            R::Extra(_) => match reg.address() - b.base {
                0 if b.lcr.load(SeqCst) == 0x80 => b.dll.store(value, SeqCst),
                0 => {
                    assert!(b.tx.swap(value, SeqCst) == 0);
                    b.status.fetch_and(!TEMT, SeqCst);
                }
                4 => b.ier.store(value, SeqCst),
                8 => assert!(value == 7),
                12 => b.lcr.store(value, SeqCst),
                _ => panic!(),
            },
            _ => panic!(),
        }
    }
}

fn masks(primask: u32, basepri: u32) {
    let (p, b): (u32, u32);
    // SAFETY: read the two masks on this privileged Cortex-M3.
    unsafe { asm!("mrs {}, primask", "mrs {}, basepri", out(reg) p, out(reg) b, options(nostack)) };
    assert!(p == primask && b == basepri);
}

fn enabled() -> u32 {
    // SAFETY: the model's NVIC ISER0 is an aligned readable word.
    unsafe { (0xe000_e100 as *const u32).read_volatile() }
}

type Channel<P> = Port<P, 8, 8>;

fn start<P: Line>(port: &Channel<P>, bank: &'static Bank) {
    let mut bus = Bus(bank);
    let Ok(clock) = hw::Clocks::read(&mut bus) else {
        exit(c"FAIL clock\n", false);
    };
    assert!(clock.core_hz() == 25_000_000);
    assert!(port.start(&mut bus, clock, 115_200).is_ok());
    masks(0, 0);
    // SAFETY: IPR bytes for IRQ6 and IRQ29 are readable in this model.
    let priority = unsafe { ((0xe000_e400 + P::IRQ) as *const u8).read_volatile() };
    assert!(priority == 0xc0 && enabled() & (1 << P::IRQ) != 0);
    assert!(bank.ier.load(SeqCst) == 5 && bank.dll.load(SeqCst) == 10);
}

fn pend<P: Line>(port: &Channel<P>, bank: &'static Bank, cause: u32) {
    let before = bank.calls.load(SeqCst);
    bank.cause.store(cause, SeqCst);
    // SAFETY: privileged foreground only. Pend one owned exception and
    // restore both masks to zero before returning to normal task code.
    unsafe {
        asm!("cpsid i", "msr basepri, {}", "isb", in(reg) 0x80_u32, options(nostack));
        (0xe000_e200 as *mut u32).write_volatile(1 << P::IRQ);
        asm!("dsb", "isb", options(nostack));
        assert!(matches!(port.fault(), Ok(None)));
        masks(1, 0x80);
        asm!("cpsie i", "isb", options(nostack));
        assert!(port.read(&mut []) == Ok(0));
        masks(0, 0x80);
        assert!(bank.calls.load(SeqCst) == before);
        asm!("msr basepri, {}", "dsb", "isb", in(reg) 0_u32, options(nostack));
    }
    masks(0, 0);
    assert!(bank.calls.load(SeqCst) == before + 1);
}

fn interrupt<P: Line>(port: &Channel<P>, bank: &'static Bank) {
    let ipsr: u32;
    // SAFETY: read the current exception number inside the exported handler.
    unsafe { asm!("mrs {}, ipsr", out(reg) ipsr, options(nostack)) };
    assert!(ipsr == 16 + P::IRQ);
    let failing = bank.cause.load(SeqCst) == 6;
    let result = port.on_interrupt(&mut Bus(bank));
    masks(0, 0);
    if failing {
        assert!(result == Err(Error::Driver(uart::Error::Line(2))));
    } else {
        assert!(result.is_ok());
    }
    bank.calls.fetch_add(1, SeqCst);
}

fn queue<P: Line>(port: &Channel<P>, bank: &'static Bank, byte: u8) {
    let mut bus = Bus(bank);
    let Ok(before) = port.counters() else {
        panic!()
    };
    assert!(port.enqueue(&mut bus, &[byte]).is_ok());
    // Only seven slots remain. A rejected enqueue must keep the original byte armed.
    assert!(port.enqueue(&mut bus, &[0; 8]) == Err(Error::Driver(uart::Error::Full)));
    assert!(matches!(port.counters(), Ok(now)
        if now.rejected == before.rejected + 1 && now.overflows == 0));
    assert!(enabled() & (1 << P::IRQ) != 0);
}

fn exchange<P: Line>(port: &Channel<P>, bank: &'static Bank, byte: u8) {
    let mut bus = Bus(bank);
    assert!(bank.ier.load(SeqCst) == 7 && port.tx_idle(&mut bus) == Ok(false));
    pend(port, bank, 2);
    assert!(bank.tx.swap(0, SeqCst) == u32::from(byte) && bank.ier.load(SeqCst) == 5);
    assert!(port.tx_idle(&mut bus) == Ok(false));
    bank.status.store(TEMT | 1, SeqCst);
    assert!(port.tx_idle(&mut bus) == Ok(true));
    bank.rx.store(u32::from(!byte), SeqCst);
    pend(port, bank, 4);
    let mut data = [0; 2];
    assert!(port.read(&mut data) == Ok(1) && data == [!byte, 0]);
    assert!(port.read(&mut data) == Ok(0));
}

fn fault<P: Line>(port: &Channel<P>, bank: &'static Bank) {
    let others = enabled() & !(1 << P::IRQ);
    assert!(port.enqueue(&mut Bus(bank), &[0x77]).is_ok());
    bank.status.store(TEMT | OVERRUN, SeqCst);
    pend(port, bank, 6);
    assert!(enabled() == others && bank.ier.load(SeqCst) == 0);
    assert!(matches!(
        port.fault(),
        Ok(Some(uart::Fault {
            cause: uart::Error::Line(2),
            discarded_rx: 0,
            unsent: 1,
            tx_uncertain: false,
            cleanup_failed: false,
        }))
    ));
    assert!(
        port.enqueue(&mut Bus(bank), &[1]) == Err(Error::Driver(uart::Error::RecoveryRequired))
    );
    assert!(bank.tx.load(SeqCst) == 0);
}

macro_rules! channel {
    ($port:ident, $bank:ident, $driver:ident, $base:literal, $handler:ident) => {
        static $bank: Bank = Bank::new($base);
        // SAFETY: unique permanent owner of this synthetic route, bank,
        // IRQ line and static queues in both foreground and handler contexts.
        #[unsafe(no_mangle)]
        static $port: Channel<hw::$driver::Channel> = unsafe { Port::new() };

        // SAFETY: unique exported vector entry for this enabled channel.
        #[unsafe(no_mangle)]
        extern "C" fn $handler() {
            interrupt(&$port, &$bank);
        }
    };
}
#[cfg(feature = "uart1")]
channel!(UART1_PORT, FIRST, uart1, 0x4001_7000, Uart1Irq);
#[cfg(feature = "uart2")]
channel!(UART2_PORT, SECOND, uart2, 0x4001_5000, Uart2Irq);

fn exercise() -> ! {
    masks(0, 0);
    assert!(enabled() == 0);
    #[cfg(feature = "uart1")]
    start(&UART1_PORT, &FIRST);
    #[cfg(feature = "uart2")]
    start(&UART2_PORT, &SECOND);

    // Both queues are live before the first IRQ. Neither may drain the other.
    #[cfg(feature = "uart1")]
    queue(&UART1_PORT, &FIRST, 0x12);
    #[cfg(feature = "uart2")]
    queue(&UART2_PORT, &SECOND, 0x34);
    #[cfg(feature = "uart1")]
    exchange(&UART1_PORT, &FIRST, 0x12);
    #[cfg(feature = "uart2")]
    exchange(&UART2_PORT, &SECOND, 0x34);

    // Keep a second-port request queued across the first port's overrun.
    #[cfg(all(feature = "uart1", feature = "uart2"))]
    queue(&UART2_PORT, &SECOND, 0x56);
    #[cfg(feature = "uart1")]
    fault(&UART1_PORT, &FIRST);
    #[cfg(all(feature = "uart2", not(feature = "uart1")))]
    fault(&UART2_PORT, &SECOND);
    #[cfg(all(feature = "uart1", feature = "uart2"))]
    {
        assert!(matches!(UART1_PORT.counters(), Ok(c) if c.rejected == 1 && c.overflows == 0));
        assert!(matches!(UART2_PORT.counters(), Ok(c) if c.rejected == 2 && c.overflows == 0));
        exchange(&UART2_PORT, &SECOND, 0x56);
        assert!(UART2_PORT.isolate(&mut Bus(&SECOND)).is_ok());
        assert!(SECOND.ier.load(SeqCst) == 0);
    }
    masks(0, 0);
    assert!(enabled() == 0);
    exit(c"PASS uart-irq rx tx masks fault isolated\n", true)
}
