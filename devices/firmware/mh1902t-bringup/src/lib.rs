//! ARMv7-M runtime bindings shared by the simulator and SDK reference links.
#![no_std]

/// Wait for the next enabled interrupt.
#[cfg(not(feature = "freertos"))]
pub fn wait_for_interrupt() {
    // SAFETY: executes on the Cortex-M target with no stack or memory operands.
    unsafe {
        core::arch::asm!("wfi", options(nostack));
    }
}

#[cfg(feature = "freertos")]
unsafe extern "C" {
    /// Start the static idle and heartbeat tasks once after vector setup.
    /// # Safety
    /// Requires privileged thread mode, a valid MSP and initialized clocks.
    pub fn start_scheduler() -> !;
}

// Preserve the reference API while sharing the verified tick ABI with consumers.
#[cfg(feature = "freertos")]
pub use moteframe_runtime_freertos::{delay as vTaskDelay, ticks as xTaskGetTickCount};
