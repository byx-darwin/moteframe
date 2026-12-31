//! MPS2-AN385 only. IRQ6 uses the NVIC, with no UART hardware or driver.
#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    ffi::{CStr, c_void},
    sync::atomic::{AtomicU32, Ordering},
};
use moteframe_runtime_freertos::{Error, Scheduler, StaticTask, delay, take_notification, ticks};

// SAFETY: this binary owns the only vector table and aligned model memory map.
// Reset initializes RAM with configurable interrupts masked.
global_asm!(
    mh1902t_rt::startup!(""),
    entry = sym boot,
    timer0 = const 0,
    uart1 = const 1,
    uart2 = const 0,
);

// SAFETY: policy.c defines exactly one no-argument factory with this ABI.
unsafe extern "C" {
    fn create_worker() -> *mut c_void;
}
// SAFETY: only this task owns the C factory, static stack and TCB. Its entry
// never returns and neither the task nor its storage is deleted or recycled.
static WORKER: StaticTask = unsafe { StaticTask::new(create_worker) };

// SAFETY: exported once for the loader to corrupt .data or seed .bss before Reset.
#[unsafe(no_mangle)]
static COOKIE: AtomicU32 = AtomicU32::new(0x1902);
// SAFETY: the only IRQ ledger shared between worker, idle hook and IRQ6.
#[unsafe(no_mangle)]
static EVENT: AtomicU32 = AtomicU32::new(0);
const INVALID: u32 = 1;
const REJECTED: u32 = 2;
const VALID: u32 = 3;
const NOTIFIED: u32 = 4;

fn exit(message: &'static CStr, success: bool) -> ! {
    // SAFETY: QEMU semihosting only. WRITE0 reads a static NUL-terminated
    // string, EXIT takes an integer reason and terminates the machine.
    unsafe {
        asm!("bkpt #0xab", inout("r0") 4_u32 => _, inout("r1") message.as_ptr() => _, options(nostack));
        asm!("bkpt #0xab", in("r0") 0x18_u32,
            in("r1") if success { 0x20026_u32 } else { 0x20023_u32 }, options(noreturn));
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(c"FAIL panic\n", false)
}

macro_rules! trap {
    ($name:ident, $message:literal) => {
        // SAFETY: each model trap is defined once and cannot unwind.
        #[unsafe(no_mangle)]
        extern "C" fn $name() -> ! {
            exit($message, false)
        }
    };
}
trap!(Unexpected, c"FAIL exception\n");
trap!(HardFault, c"FAIL hard fault\n");
trap!(KernelAssert, c"FAIL kernel\n");

extern "C" fn boot() -> ! {
    if COOKIE.load(Ordering::Relaxed) != 0x1902 || EVENT.load(Ordering::Relaxed) != 0 {
        exit(c"FAIL startup\n", false);
    }
    // SAFETY: single-core Reset, one kernel, no other task factory or IRQ enabled.
    let Ok(mut scheduler) = (unsafe { Scheduler::claim() }) else {
        exit(c"FAIL claim\n", false);
    };
    if scheduler.create(&WORKER).is_err() || scheduler.create(&WORKER) != Err(Error::AlreadyCreated)
    {
        exit(c"FAIL create\n", false);
    }
    // SAFETY: the only worker is ready, static idle storage is provided and
    // Svc, PendSv and SysTick are exclusively installed by the ARM_CM3 port.
    match unsafe { scheduler.start() } {
        Ok(never) => match never {},
        Err(_) => exit(c"FAIL scheduler\n", false),
    }
}

// SAFETY: unique task entry for the C policy. The unused argument is always NULL.
#[unsafe(no_mangle)]
extern "C" fn worker(_: *mut c_void) -> ! {
    // SAFETY: running task, outside critical sections. Slot zero belongs to us.
    unsafe {
        let before = ticks();
        delay(3);
        let after = ticks();
        if before != 0xffff_fffe || after != 1 {
            exit(c"FAIL delay\n", false);
        }

        // Only the idle task may pend IRQ6, so this worker must have blocked.
        EVENT.store(INVALID, Ordering::Release);
        if take_notification(2) != 0
            || ticks().wrapping_sub(after) != 2
            || EVENT.load(Ordering::Acquire) != REJECTED
        {
            exit(c"FAIL timeout\n", false);
        }

        // A yield in the ISR must wake the higher priority task before the
        // next tick. A single take must return and clear both counts.
        let start = ticks();
        EVENT.store(VALID, Ordering::Release);
        if take_notification(3) != 2
            || ticks() != start
            || EVENT.load(Ordering::Acquire) != NOTIFIED
            || take_notification(0) != 0
        {
            exit(c"FAIL wake\n", false);
        }
    }
    exit(
        c"PASS freertos-task rollover delay timeout IRQ6 rejected notified\n",
        true,
    )
}

// SAFETY: the sole idle hook. It cannot block on a FreeRTOS primitive.
#[unsafe(no_mangle)]
extern "C" fn vApplicationIdleHook() {
    let priority = match EVENT.load(Ordering::Acquire) {
        INVALID => 0x40,
        VALID => 0x80,
        _ => {
            // SAFETY: periodic SysTick remains enabled during model sleep.
            unsafe { asm!("wfi", options(nostack)) };
            return;
        }
    };
    // SAFETY: the model owns IRQ6. IPR6 accepts a byte priority. ISER0 and
    // ISPR0 set only the indicated bit. No physical interrupt line is driven.
    unsafe {
        (0xe000_e406 as *mut u8).write_volatile(priority);
        (0xe000_e100 as *mut u32).write_volatile(1 << 6);
        (0xe000_e200 as *mut u32).write_volatile(1 << 6);
        asm!("dsb", "isb", options(nostack));
    }
}

// SAFETY: vector 22 is uniquely bound to this synthetic external IRQ.
#[unsafe(no_mangle)]
extern "C" fn Uart1Irq() {
    // SAFETY: running single-core scheduler, live worker, real external IRQ.
    // The bridge must reject an invalid priority before any kernel call.
    let result = unsafe { WORKER.notify_from_isr() };
    let observed = match (EVENT.load(Ordering::Acquire), result) {
        (INVALID, Err(Error::InvalidInterrupt)) => REJECTED,
        (VALID, Ok(())) => {
            // SAFETY: same valid IRQ, before the pending context switch.
            if unsafe { WORKER.notify_from_isr() }.is_err() {
                exit(c"FAIL second give\n", false);
            }
            NOTIFIED
        }
        _ => exit(c"FAIL IRQ6\n", false),
    };
    EVENT.store(observed, Ordering::Release);
}
