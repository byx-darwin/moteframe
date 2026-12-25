//! Opt-in firmware services for one boot. No OS, allocator or hardware dependencies.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "logging")]
pub mod logging;
#[cfg(feature = "resources")]
pub mod resources;

#[cfg(any(feature = "diagnostics", feature = "logging"))]
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
#[cfg(feature = "logging")]
use logging::{Level, Log, Outcome};

/// Boot and fault recorder. Feature selection removes unused fields.
pub struct Monitor {
    #[cfg(feature = "logging")]
    log: Log<4>,
    #[cfg(feature = "logging")]
    lost: AtomicU32,
    #[cfg(feature = "diagnostics")]
    stage: AtomicU32,
    #[cfg(feature = "diagnostics")]
    first: AtomicU32,
    #[cfg(feature = "diagnostics")]
    last: AtomicU32,
    #[cfg(feature = "diagnostics")]
    faults: AtomicU32,
}

impl core::fmt::Debug for Monitor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Monitor").finish_non_exhaustive()
    }
}

/// Shared recorder for the single boot domain of a firmware image.
#[cfg(any(feature = "logging", feature = "diagnostics"))]
pub static BOOT: Monitor = Monitor::new();

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    /// Empty boot history. Use one monitor for both normal and failure paths.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            #[cfg(feature = "logging")]
            log: Log::new(Level::Info, 1),
            #[cfg(feature = "logging")]
            lost: AtomicU32::new(0),
            #[cfg(feature = "diagnostics")]
            stage: AtomicU32::new(0),
            #[cfg(feature = "diagnostics")]
            first: AtomicU32::new(0),
            #[cfg(feature = "diagnostics")]
            last: AtomicU32::new(0),
            #[cfg(feature = "diagnostics")]
            faults: AtomicU32::new(0),
        }
    }

    /// Startup entered after RAM initialization.
    pub fn start(&self) {
        #[cfg(feature = "diagnostics")]
        self.stage.store(1, Relaxed);
        #[cfg(feature = "logging")]
        self.record(Level::Info, 1);
    }

    /// Foreground entered. Does not certify board functionality.
    pub fn ready(&self) {
        #[cfg(feature = "diagnostics")]
        self.stage.store(2, Relaxed);
        #[cfg(feature = "logging")]
        self.record(Level::Info, 2);
    }

    /// Record a fault. Zero is reserved for no fault and maps to `u32::MAX`.
    /// Codes outside the short event range use 0xffff in the RAM trace.
    pub fn fail(&self, code: u32) {
        let code = if code == 0 { u32::MAX } else { code };
        #[cfg(feature = "diagnostics")]
        {
            let _ = self.first.compare_exchange(0, code, Relaxed, Relaxed);
            self.last.store(code, Relaxed);
            let _ = self
                .faults
                .try_update(Relaxed, Relaxed, |n| n.checked_add(1));
        }
        #[cfg(feature = "logging")]
        self.record(Level::Error, u16::try_from(code).unwrap_or(u16::MAX));
        #[cfg(not(any(feature = "diagnostics", feature = "logging")))]
        let _ = code;
    }

    #[cfg(feature = "logging")]
    fn record(&self, level: Level, code: u16) {
        if matches!(
            self.log.emit(level, 0, code),
            Outcome::Busy | Outcome::Overwrote
        ) {
            let _ = self.lost.try_update(Relaxed, Relaxed, |n| n.checked_add(1));
        }
    }

    /// Read a boot event by age. Module zero carries boot state and failures.
    #[cfg(feature = "logging")]
    #[must_use]
    pub fn recent(&self, age: usize) -> Option<(Level, u8, u16)> {
        self.log.recent(age)
    }

    /// Count overwritten and contended records.
    #[cfg(feature = "logging")]
    #[must_use]
    pub fn lost(&self) -> u32 {
        self.lost.load(Relaxed)
    }

    /// Independent observations. Quiesce producers before interpreting as a group.
    #[cfg(feature = "diagnostics")]
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            stage: self.stage.load(Relaxed),
            first: self.first.load(Relaxed),
            last: self.last.load(Relaxed),
            faults: self.faults.load(Relaxed),
        }
    }
}

/// Current boot observations.
#[cfg(feature = "diagnostics")]
pub struct Snapshot {
    /// Last progress point (0 reset, 1 startup, 2 foreground).
    pub stage: u32,
    /// First failure, retained across later cleanup faults.
    pub first: u32,
    /// Most recently reported failure.
    pub last: u32,
    /// Saturating number of fault reports.
    pub faults: u32,
}
#[cfg(feature = "diagnostics")]
impl Snapshot {
    /// Faults take precedence over the progress marker.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.first != 0
    }
}
#[cfg(feature = "diagnostics")]
impl core::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Snapshot")
            .field("failed", &self.failed())
            .finish_non_exhaustive()
    }
}
