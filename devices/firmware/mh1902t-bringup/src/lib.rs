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
    /// # Safety
    /// Call from the running task with 32-bit TickType_t.
    pub fn xTaskGetTickCount() -> u32;
    /// # Safety
    /// Only callable from a running task outside critical sections.
    pub fn vTaskDelay(ticks: u32);
}
