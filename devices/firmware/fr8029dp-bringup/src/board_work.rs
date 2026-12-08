//! Board work during BLE service and before confirming an OTA trial.
use core::{fmt, num::NonZeroU32};

/// Board-owned display, input and other bounded work for both runtimes.
pub trait BoardWork {
    /// Advance work within the current radio service window.
    ///
    /// The radio runtime attaches its monotonic service time to each window.
    fn step(&mut self, window: WorkWindow<'_>);

    /// Check the local facilities required to accept a verified OTA candidate.
    ///
    /// The same board owns its peripherals during this check and later work.
    /// The trial watchdog is already armed. Keep tests bounded and return
    /// false if any required facility fails. No radio event has been scheduled.
    /// Leave QSPI0 and the boot watchdog under the boot path's control.
    #[cfg(feature = "ble-ab-ota")]
    fn check_trial(&mut self) -> bool;

    /// Process one local role or OTA event using this board's existing state.
    ///
    /// On the first call the runner has settled the boot trial and no BLE role
    /// is active yet. A configured product can submit its first validated
    /// Central request then. Later calls also occur between scan and connection
    /// operations. Read already-collected input and submit requests here.
    /// Leave bus operations to [Self::step] or [Self::maintenance_input].
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    fn local_control(&mut self, _control: crate::local_maintenance::Control<'_>) {}

    /// Sample a local cancellation control while a detached OTA waits to resume.
    /// Use the window for at most one bounded input read. Buffer the event for
    /// [Self::local_control]. Rendering, display transitions and storage work
    /// remain deferred until regular [Self::step] calls resume.
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    fn maintenance_input(&mut self, _window: WorkWindow<'_>) {}
}

/// A foreground opportunity to run one synchronous display or input operation.
///
/// The board retains its pending work and supplies a worst-case budget that
/// includes bus cleanup. An operation that starts consumes this opportunity
/// even if it fails. The next BLE pass supplies a fresh window.
pub struct WorkWindow<'a> {
    sample_us: &'a dyn Fn() -> u32,
    now_us: Option<u64>,
    consumed: bool,
}

impl fmt::Debug for WorkWindow<'_> {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("WorkWindow")
            .field("now_us", &self.now_us)
            .field("consumed", &self.consumed)
            .finish_non_exhaustive()
    }
}

impl<'a> WorkWindow<'a> {
    /// Publish a new opportunity for the board scheduler.
    #[must_use]
    pub const fn new(sample_us: &'a dyn Fn() -> u32) -> Self {
        Self {
            sample_us,
            now_us: None,
            consumed: false,
        }
    }

    /// Attach the monotonic time sampled in this foreground service pass.
    #[must_use]
    pub const fn with_time(mut self, now_us: u64) -> Self {
        self.now_us = Some(now_us);
        self
    }

    /// Return the service timestamp in microseconds, independent of admission.
    ///
    /// This snapshot can drive foreground timers, such as panel idle or touch
    /// expiry. Use a live clock for deadlines inside a bus transaction. Time
    /// advances while the radio timer is running and is retained across role
    /// changes. Manually created windows may omit the timestamp.
    #[must_use]
    pub const fn now_us(&self) -> Option<u64> {
        self.now_us
    }

    /// Invoke the board scheduler only after the foreground grants permission.
    pub fn offer(eligible: bool, sample_us: &'a dyn Fn() -> u32, board: impl FnOnce(Self)) {
        if eligible {
            board(Self::new(sample_us));
        }
    }

    /// Sample the live radio window and run the operation if its full cost fits.
    /// Returns `None` when deferred. A successful admission does not preempt
    /// operations that exceed the supplied worst-case duration.
    pub fn run<T>(
        &mut self,
        worst_case_us: NonZeroU32,
        operation: impl FnOnce() -> T,
    ) -> Option<T> {
        if self.consumed || (self.sample_us)() < worst_case_us.get() {
            return None;
        }
        self.consumed = true;
        Some(operation())
    }
}
