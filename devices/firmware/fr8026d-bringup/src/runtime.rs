//! Local executable startup and exception handlers, excluded from reusable board libraries.
#[cfg(feature = "critical-section")]
use core::arch::asm;
use core::{arch::global_asm, panic::PanicInfo};
global_asm!(include_str!("startup.s"));
#[cfg(feature = "critical-section")]
struct SingleCore;
#[cfg(feature = "critical-section")]
critical_section::set_impl!(SingleCore);

#[cfg(feature = "critical-section")]
// SAFETY: This image runs on one core. All firmware critical sections mask
// interrupts and restore PRIMASK to its previous value, including nested calls.
unsafe impl critical_section::Impl for SingleCore {
    unsafe fn acquire() -> critical_section::RawRestoreState {
        let primask: u32;
        // SAFETY: Privileged code on the sole Cortex-M33 CPU.
        unsafe { asm!("mrs {}, PRIMASK", "cpsid i", out(reg) primask, options(nostack)) }
        primask & 1 != 0
    }

    unsafe fn release(was_masked: critical_section::RawRestoreState) {
        if !was_masked {
            // SAFETY: The matching acquire observed interrupts enabled.
            unsafe { asm!("cpsie i", options(nostack)) }
        }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    fr8026d_bringup::fr26_fail(0xb003)
}
