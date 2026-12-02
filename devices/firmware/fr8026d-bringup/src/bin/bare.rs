#![no_std]
#![no_main]

#[path = "../runtime.rs"]
mod runtime;

use core::sync::atomic::Ordering::Relaxed;
use fr8026d_bringup::{Probe, fr26_phase, verify_startup};

#[unsafe(no_mangle)]
pub extern "C" fn fr26_main() -> ! {
    verify_startup();
    // SAFETY: Reset enters this function once with exclusive board ownership.
    let mut probe = unsafe { Probe::claim() };
    fr26_phase.store(1, Relaxed);
    loop {
        probe.poll();
    }
}
