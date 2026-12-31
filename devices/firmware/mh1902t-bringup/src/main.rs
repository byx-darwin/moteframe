//! Cortex-M3 execution harness for the MH1902T port. No silicon or board I/O.
#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
    sync::atomic::{AtomicU32, Ordering},
};

// SAFETY: model.x defines the aligned bounds and 16 core vectors. Reset
// initializes .data and .bss with interrupts masked before entering Rust.
global_asm!(
    include_str!("reset.s"),
    mh1902t_rt::init_ram!(
        r"    /* QEMU starts with zero-filled RAM. Detect skipped BSS initialization. */
    ldr r0, =BEATS
    movs r1, #1
    str r1, [r0]
"
    ),
    "bl model_main",
    "b ModelFault"
);

const PERIOD: u32 = 100;
const COOKIE: u32 = 0x1902_0001;
#[unsafe(no_mangle)]
static INITIALIZED: AtomicU32 = AtomicU32::new(COOKIE);
#[unsafe(no_mangle)]
static BEATS: AtomicU32 = AtomicU32::new(0);

// The model exits via Arm semihosting. No production image uses this interface.
fn finish(message: &'static core::ffi::CStr, passed: bool) -> ! {
    // SAFETY: SYS_WRITE0 sees an immutable NUL-terminated string for the
    // whole call. SYS_EXIT consumes an integer reason and never returns.
    unsafe {
        asm!("bkpt #0xab", inout("r0") 4_u32 => _, inout("r1") message.as_ptr() => _,
            options(nostack));
        asm!("bkpt #0xab", in("r0") 0x18_u32, in("r1") if passed { 0x20026_u32 } else { 0x20023_u32 },
            options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    finish(c"FAIL PANIC\n", false)
}

#[unsafe(no_mangle)]
extern "C" fn ModelFault() -> ! {
    finish(c"FAIL UNEXPECTED_EXCEPTION\n", false)
}

#[unsafe(no_mangle)]
extern "C" fn HardFault() -> ! {
    finish(c"FAIL HARD_FAULT\n", false)
}

#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn SchedulerError() -> ! {
    finish(c"FAIL SCHEDULER_ERROR\n", false)
}

#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn StackOverflow() -> ! {
    finish(c"FAIL STACK_OVERFLOW\n", false)
}

#[cfg(feature = "freertos")]
#[unsafe(no_mangle)]
extern "C" fn KernelAssert() -> ! {
    finish(c"FAIL KERNEL_ASSERT\n", false)
}

#[unsafe(no_mangle)]
extern "C" fn model_main() -> ! {
    if INITIALIZED.swap(0, Ordering::Relaxed) != COOKIE {
        finish(c"FAIL INIT_DATA_ERROR\n", false);
    }
    if BEATS.load(Ordering::Relaxed) != 0 {
        finish(c"FAIL BSS_ERROR\n", false);
    }
    runtime::start()
}

// Only MPS2-AN385: Timer 0 is a free-running 25 MHz down-counter.
// It keeps counting in WFI, independently of the scheduler's tick count.
fn reference_start() {
    // SAFETY: this model owns the CMSDK APB timer. No IRQ or external input.
    unsafe {
        (0x4000_0000 as *mut u32).write_volatile(0);
        (0x4000_0008 as *mut u32).write_volatile(u32::MAX);
        (0x4000_0000 as *mut u32).write_volatile(1);
    }
}

fn reference_cycles() -> u32 {
    // SAFETY: read-only timer value in the selected QEMU machine.
    unsafe { (0x4000_0004 as *const u32).read_volatile() }
}

fn check_systick() {
    // SAFETY: both models use periodic SysTick without tickless idle. Neither
    // consumes COUNTFLAG, which is cleared by reading the control register.
    let (control, reload) = unsafe {
        (
            (0xe000_e010 as *const u32).read_volatile(),
            (0xe000_e014 as *const u32).read_volatile(),
        )
    };
    if control & 7 != 7 || reload != RELOAD {
        finish(c"FAIL SYSTICK_CONFIG\n", false);
    }
}

#[unsafe(no_mangle)]
extern "C" fn heartbeat(_: *mut core::ffi::c_void) -> ! {
    check_systick();
    reference_start();
    let mut previous = reference_cycles();
    let mut last = runtime::ticks();
    for _ in 0..3 {
        runtime::wait(last);
        let now = runtime::ticks();
        let current = reference_cycles();
        let elapsed = previous.wrapping_sub(current);
        check_systick();
        // Allow a tick of initial phase and a tick for interrupt/wakeup latency.
        if !(100..=101).contains(&now.wrapping_sub(last))
            || !(2_450_000..=2_550_000).contains(&elapsed)
        {
            finish(c"FAIL HEARTBEAT_PERIOD\n", false);
        }
        previous = current;
        last = now;
        BEATS.fetch_add(1, Ordering::Relaxed);
    }
    if BEATS.load(Ordering::Relaxed) != 3 {
        finish(c"FAIL HEARTBEAT_COUNT\n", false);
    }
    finish(runtime::PASS, true)
}

// Both runtimes must agree with the model's exact 1 kHz divider.
const RELOAD: u32 = match mh1902t_chip::systick_reload(25_000_000, 1000) {
    Some(value @ 24_999) => value,
    _ => panic!("invalid model clock"),
};

#[cfg(not(feature = "freertos"))]
mod runtime {
    use super::{AtomicU32, Ordering, PERIOD, RELOAD, asm};
    pub const PASS: &core::ffi::CStr = c"PASS bare 3\n";
    static TICKS: AtomicU32 = AtomicU32::new(0);

    #[unsafe(no_mangle)]
    extern "C" fn SysTick() {
        TICKS.fetch_add(1, Ordering::Relaxed);
    }

    #[unsafe(no_mangle)]
    extern "C" fn Svc() -> ! {
        super::ModelFault()
    }
    #[unsafe(no_mangle)]
    extern "C" fn PendSv() -> ! {
        super::ModelFault()
    }

    pub fn ticks() -> u32 {
        TICKS.load(Ordering::Relaxed)
    }

    pub fn wait(start: u32) {
        while ticks().wrapping_sub(start) < PERIOD {
            mh1902t_bringup::wait_for_interrupt();
        }
    }

    pub fn start() -> ! {
        // SAFETY: the bare model owns SysTick exclusively. Reset masked IRQs
        // and installed our handler before this point.
        unsafe {
            (0xe000_e014 as *mut u32).write_volatile(RELOAD);
            (0xe000_e018 as *mut u32).write_volatile(0);
            (0xe000_e010 as *mut u32).write_volatile(7);
            asm!("cpsie i", "isb", options(nostack));
        }
        super::heartbeat(core::ptr::null_mut())
    }
}

#[cfg(feature = "freertos")]
mod runtime {
    pub const PASS: &core::ffi::CStr = c"PASS freertos 3\n";

    use mh1902t_bringup::{start_scheduler, vTaskDelay, xTaskGetTickCount};

    pub fn start() -> ! {
        // SAFETY: reset path only, the bridge owns both static tasks.
        unsafe { start_scheduler() }
    }
    pub fn ticks() -> u32 {
        // SAFETY: called by the scheduled task with 32-bit TickType_t.
        unsafe { xTaskGetTickCount() }
    }
    pub fn wait(_: u32) {
        // SAFETY: called from the running heartbeat task outside a critical section.
        unsafe { vTaskDelay(super::PERIOD) }
    }
}
