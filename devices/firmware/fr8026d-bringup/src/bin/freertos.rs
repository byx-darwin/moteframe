#![no_std]
#![no_main]

#[path = "../runtime.rs"]
mod runtime;

use core::{ffi::c_void, sync::atomic::Ordering::Relaxed};
use fr8026d_bringup::{Probe, fr26_phase, verify_startup};

unsafe extern "C" {
    fn fr26_start_scheduler() -> !;
    fn vTaskDelay(ticks: u32);
}

#[unsafe(no_mangle)]
pub extern "C" fn fr26_main() -> ! {
    verify_startup();
    fr26_phase.store(2, Relaxed);
    // SAFETY: Called exactly once from privileged Thread mode with VTOR installed.
    unsafe { fr26_start_scheduler() }
}

#[unsafe(no_mangle)]
pub extern "C" fn fr26_heartbeat_task(_: *mut c_void) -> ! {
    // SAFETY: Only this statically allocated application task polls the board.
    let mut probe = unsafe { Probe::claim() };
    fr26_phase.store(3, Relaxed);
    loop {
        probe.poll();
        // SAFETY: The task runs with the scheduler active. The configured tick is 32-bit.
        unsafe { vTaskDelay(100) };
    }
}
