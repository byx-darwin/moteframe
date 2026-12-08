//! DWT clock and timer queue serviced by the dedicated foreground runner.
use core::{arch::asm, cell::RefCell, task::Waker};

use embassy_time_driver::Driver;
use embassy_time_queue_utils::queue_generic::ConstGenericQueue;

#[cfg(feature = "ble-service-timing")]
pub(super) mod timing;

const CYCLES_PER_US: u64 = (crate::CLOCK_HZ / 1_000_000) as u64;

struct ClockState {
    last: Option<u32>,
    cycles: u64,
    timers: ConstGenericQueue<4>,
}

impl ClockState {
    fn now(&mut self) -> u64 {
        if let Some(last) = self.last {
            let next = crate::cycle_clock::cycle_count();
            self.last = Some(next);
            self.cycles = self
                .cycles
                .saturating_add(u64::from(next.wrapping_sub(last)));
        }
        self.cycles / CYCLES_PER_US
    }
}

struct Clock(critical_section::Mutex<RefCell<ClockState>>);

embassy_time_driver::time_driver_impl!(static CLOCK: Clock = Clock(critical_section::Mutex::new(
    RefCell::new(ClockState { last: None, cycles: 0, timers: ConstGenericQueue::new() })
)));

impl Driver for Clock {
    fn now(&self) -> u64 {
        critical_section::with(|cs| self.0.borrow_ref_mut(cs).now())
    }

    fn schedule_wake(&self, at: u64, waker: &Waker) {
        critical_section::with(|cs| self.0.borrow_ref_mut(cs).timers.schedule_wake(at, waker));
    }
}

pub(super) fn start() -> Option<()> {
    let start = crate::cycle_clock::enable_cycle_clock()?;
    critical_section::with(|cs| CLOCK.0.borrow_ref_mut(cs).last = Some(start));
    Some(())
}

pub(super) fn stop() {
    critical_section::with(|cs| {
        let mut state = CLOCK.0.borrow_ref_mut(cs);
        state.now();
        state.last = None;
        state.timers = ConstGenericQueue::new();
    });
}

pub(super) fn wake_due() -> u64 {
    critical_section::with(|cs| {
        let mut state = CLOCK.0.borrow_ref_mut(cs);
        let now = state.now();
        state.timers.next_expiration(now);
        now
    })
}

struct Interrupts;
critical_section::set_impl!(Interrupts);

// SAFETY: The DP image is single-core. Preserve inherited PRIMASK even
// when called from a FreeRTOS critical section or a nested Rust section.
unsafe impl critical_section::Impl for Interrupts {
    unsafe fn acquire() -> bool {
        let mask: u32;
        // SAFETY: This firmware runs in privileged Thread mode.
        unsafe {
            asm!("mrs {}, PRIMASK", "cpsid i", out(reg) mask, options(nostack, preserves_flags));
        }
        mask & 1 != 0
    }

    unsafe fn release(masked: bool) {
        // SAFETY: This restores the interrupt mask saved by acquire.
        unsafe {
            asm!("msr PRIMASK, {}", in(reg) u32::from(masked), options(nostack, preserves_flags));
        }
    }
}
