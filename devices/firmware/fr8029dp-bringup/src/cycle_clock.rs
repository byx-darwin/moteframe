//! Cortex-M33 DWT time base used by the diagnostic peripherals.

pub(crate) fn cycle_count() -> u32 {
    // SAFETY: Aligned DWT cycle count, enabled before running the probe.
    unsafe { (0xe000_1004 as *const u32).read_volatile() }
}

pub(crate) fn enable_cycle_clock() -> Option<u32> {
    const DEMCR: *mut u32 = 0xe000_edfc as *mut u32;
    const DWT_CTRL: *mut u32 = 0xe000_1000 as *mut u32;
    // SAFETY: The debugger-armed diagnostic uses the Cortex-M33 trace
    // enable and cycle counter only. Preserve all other debug settings.
    unsafe {
        DEMCR.write_volatile(DEMCR.read_volatile() | (1 << 24));
        let ctrl = DWT_CTRL.read_volatile();
        if ctrl & (1 << 25) != 0 {
            return None;
        }
        DWT_CTRL.write_volatile(ctrl | 1);
    }
    let start = cycle_count();
    for _ in 0..32 {
        if cycle_count() != start {
            return Some(start);
        }
    }
    None
}
