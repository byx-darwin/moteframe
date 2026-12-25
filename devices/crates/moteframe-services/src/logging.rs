//! Bounded RAM trace. No formatting, I/O, allocation or waiting on a lock.
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// Maximum verbosity in increasing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Level {
    /// Failure.
    Error = 1,
    /// Degraded operation.
    Warn,
    /// State transition.
    Info,
    /// Development trace.
    Debug,
}

/// Result of one non-blocking publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Stored in a free slot.
    Written,
    /// Replaced the oldest entry.
    Overwrote,
    /// Excluded by level or module.
    Filtered,
    /// No slots configured.
    Disabled,
    /// Interrupted another writer. The event was dropped.
    Busy,
}

/// Fixed-size event history. Use only public numeric event IDs, never raw data.
pub struct Log<const N: usize> {
    level: Level,
    modules: u32,
    busy: AtomicBool,
    next: AtomicUsize,
    slots: [AtomicU32; N],
}

impl<const N: usize> Log<N> {
    /// Module IDs correspond to set bits in the mask.
    #[must_use]
    pub const fn new(level: Level, modules: u32) -> Self {
        Self {
            level,
            modules,
            busy: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            slots: [const { AtomicU32::new(0) }; N],
        }
    }

    /// Attempt once, even when used from an interrupt.
    #[must_use]
    pub fn emit(&self, level: Level, module: u8, code: u16) -> Outcome {
        if N == 0 {
            return Outcome::Disabled;
        }
        if level as u8 > self.level as u8 || module >= 32 || self.modules & (1 << module) == 0 {
            return Outcome::Filtered;
        }
        if self.busy.swap(true, Ordering::Acquire) {
            return Outcome::Busy;
        }
        // Keep the bound visible to LLVM even when the cursor comes from RAM.
        let i = self.next.load(Ordering::Relaxed) % N;
        let word = (u32::from(level as u8) << 24) | (u32::from(module) << 16) | u32::from(code);
        let old = self.slots[i].swap(word, Ordering::Relaxed);
        self.next
            .store(if i + 1 == N { 0 } else { i + 1 }, Ordering::Release);
        self.busy.store(false, Ordering::Release);
        if old == 0 {
            Outcome::Written
        } else {
            Outcome::Overwrote
        }
    }

    /// Read one whole record, newest first. The history may advance between reads.
    #[must_use]
    pub fn recent(&self, age: usize) -> Option<(Level, u8, u16)> {
        if age >= N {
            return None;
        }
        let next = self.next.load(Ordering::Acquire);
        let [severity, module, hi, lo] = self.slots[(next + N - 1 - age) % N]
            .load(Ordering::Relaxed)
            .to_be_bytes();
        let level = match severity {
            1 => Level::Error,
            2 => Level::Warn,
            3 => Level::Info,
            4 => Level::Debug,
            _ => return None,
        };
        Some((level, module, u16::from_be_bytes([hi, lo])))
    }
}

impl<const N: usize> core::fmt::Debug for Log<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Log")
            .field("capacity", &N)
            .finish_non_exhaustive()
    }
}
