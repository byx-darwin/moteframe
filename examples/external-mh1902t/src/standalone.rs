//! Synthetic final link only. No clock, device, kernel or peripheral initialization.
#![no_std]
#![no_main]

use core::{
    arch::global_asm,
    hint::spin_loop,
    panic::PanicInfo,
    sync::atomic::{AtomicU32, Ordering},
};

// SAFETY: this binary owns the only table and reset handler. Its linker
// policy reserves an aligned MSP. No hook runs before RAM initialization.
global_asm!(
    mh1902t_rt::startup!(""),
    entry = sym start,
    timer0 = const 0,
    uart1 = const cfg!(feature = "uart1") as u32,
    uart2 = const cfg!(feature = "uart2") as u32,
);

// SAFETY: this firmware owns the uniquely named probe symbol. Exporting
// it keeps the .data copy observable in an optimized link.
#[unsafe(no_mangle)]
static COOKIE: AtomicU32 = AtomicU32::new(0x1902);
static RESULT: AtomicU32 = AtomicU32::new(0);

fn halt(code: u32) -> ! {
    RESULT.store(code, Ordering::Relaxed);
    loop {
        spin_loop();
    }
}

extern "C" fn start() -> ! {
    if COOKIE.load(Ordering::Relaxed) != 0x1902 || RESULT.load(Ordering::Relaxed) != 0 {
        halt(1);
    }
    if external_mh1902t::serial_plan().is_err() {
        halt(2);
    }
    halt(3)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    halt(4)
}

macro_rules! trap {
    ($name:ident, $code:literal) => {
        // SAFETY: the firmware supplies each named vector exactly once.
        // Distinct trap codes keep handlers distinguishable after optimization.
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> ! {
            halt($code)
        }
    };
}

trap!(Unexpected, 5);
trap!(HardFault, 6);
trap!(Svc, 7);
trap!(PendSv, 8);
trap!(SysTick, 9);
#[cfg(feature = "uart1")]
trap!(Uart1Irq, 10);
#[cfg(feature = "uart2")]
trap!(Uart2Irq, 11);
