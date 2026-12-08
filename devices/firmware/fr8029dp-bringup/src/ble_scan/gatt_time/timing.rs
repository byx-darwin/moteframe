//! Optional SWD counters for the foreground service window.

use super::{CLOCK, Driver};
use crate::service_timing::{ServiceTiming, Status};
use core::sync::atomic::{AtomicU32, Ordering};

#[unsafe(no_mangle)]
static fr29dp_ble_gap_limit_us: AtomicU32 = AtomicU32::new(0);

// State, applied limit, poll attempts, largest gap in microseconds.
#[unsafe(no_mangle)]
static fr29dp_ble_service_timing: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

pub(in crate::ble_scan) fn clear() {
    publish_status(Status::Idle);
    for field in &fr29dp_ble_service_timing[1..] {
        field.store(0, Ordering::Relaxed);
    }
}

fn publish_status(status: Status) {
    fr29dp_ble_service_timing[0].store(status as u32, Ordering::Release);
}

#[inline]
fn publish_progress(polls: u32, max_gap_us: u32) {
    fr29dp_ble_service_timing[2].store(polls, Ordering::Relaxed);
    fr29dp_ble_service_timing[3].store(max_gap_us, Ordering::Relaxed);
}

pub(in crate::ble_scan) struct Window {
    timing: ServiceTiming,
    limit_us: u32,
}

impl Window {
    pub(in crate::ble_scan) fn start() -> Self {
        let limit_us = fr29dp_ble_gap_limit_us.load(Ordering::Relaxed);
        fr29dp_ble_service_timing[1].store(limit_us, Ordering::Relaxed);
        publish_status(Status::Running);
        Self {
            timing: ServiceTiming::new(CLOCK.now()),
            limit_us,
        }
    }

    pub(in crate::ble_scan) fn invalidate(&mut self) {
        self.timing.invalidate();
    }

    pub(in crate::ble_scan) fn poll(&mut self, now_us: u64) {
        self.timing.poll(now_us);
        let (polls, max_gap_us) = self.timing.progress();
        publish_progress(polls, max_gap_us);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let report = self.timing.report(CLOCK.now(), self.limit_us);
        publish_progress(report.polls, report.max_gap_us);
        publish_status(report.status);
    }
}
