//! Boot-lifetime local SWD observations for encrypted OTA DATA Write Requests.

use core::sync::atomic::{
    AtomicU32,
    Ordering::{Relaxed, Release},
};
use moteframe_wearable_protocol::Status;

/// The SWD reader halts the core and reads these twelve consecutive u32 words.
/// Each stage publishes its count after its metadata. The secure GATT loop is the only writer.
#[repr(C)]
pub(super) struct DataTrace {
    // Count, starting offset, image byte count, uptime in milliseconds.
    arrival: [AtomicU32; 4],
    // Count, starting offset, Status (zero for success), uptime, last accepted exclusive end.
    handler: [AtomicU32; 5],
    // Count, starting offset, uptime after the local ATT outbound queue accepted the reply.
    submission: [AtomicU32; 3],
}

#[derive(Clone, Copy)]
pub(super) struct DataWrite {
    offset: u32,
    len: u32,
}

impl DataWrite {
    pub(super) fn parse(value: &[u8]) -> Option<Self> {
        let [2, a, b, c, d, image @ ..] = value else {
            return None;
        };
        let offset = u32::from_le_bytes([*a, *b, *c, *d]);
        let len = u32::try_from(image.len()).ok()?;
        Some(Self { offset, len })
    }

    pub(super) fn record(
        self,
        latest: &DataTrace,
        focus: Option<(u32, &DataTrace)>,
        update: impl Fn(&DataTrace),
    ) {
        update(latest);
        if let Some((offset, trace)) = focus
            && self.offset == offset
        {
            update(trace);
        }
    }
}

fn increment(counter: &AtomicU32) {
    counter.store(counter.load(Relaxed).saturating_add(1), Release);
}

impl DataTrace {
    pub(super) const fn new() -> Self {
        Self {
            arrival: [const { AtomicU32::new(0) }; 4],
            handler: [const { AtomicU32::new(0) }; 5],
            submission: [const { AtomicU32::new(0) }; 3],
        }
    }

    pub(super) fn record_arrival(&self, data: DataWrite, now_ms: u32) {
        let [count, last_offset, last_len, ms] = &self.arrival;
        last_offset.store(data.offset, Relaxed);
        last_len.store(data.len, Relaxed);
        ms.store(now_ms, Relaxed);
        increment(count);
    }

    pub(super) fn handle(&self, write: DataWrite, result: Result<(), Status>, now_ms: u32) {
        let [count, offset, status, ms, accepted_end] = &self.handler;
        offset.store(write.offset, Relaxed);
        status.store(result.err().map_or(0, |s| u32::from(s as u8)), Relaxed);
        ms.store(now_ms, Relaxed);
        if result.is_ok() {
            accepted_end.store(write.offset.saturating_add(write.len), Relaxed);
        }
        increment(count);
    }

    pub(super) fn submit(&self, write: DataWrite, now_ms: u32) {
        let [count, offset, ms] = &self.submission;
        offset.store(write.offset, Relaxed);
        ms.store(now_ms, Relaxed);
        increment(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrive(trace: &DataTrace, value: &[u8], ms: u32) -> Option<DataWrite> {
        DataWrite::parse(value).inspect(|data| trace.record_arrival(*data, ms))
    }

    #[test]
    fn a_selected_failure_survives_later_data_and_disabled_focus_never_records() {
        let latest = DataTrace::new();
        let focus = DataTrace::new();
        for (target, offset, result) in [
            (None, 1995, Ok(())),
            (Some(1995), 1995, Err(Status::Unavailable)),
            (Some(1995), 2052, Ok(())),
        ] {
            let data = DataWrite { offset, len: 57 };
            data.record(&latest, target.map(|offset| (offset, &focus)), |trace| {
                trace.record_arrival(data, 11);
                trace.handle(data, result, 12);
                trace.submit(data, 13);
            });
        }
        assert_eq!(
            focus.arrival.each_ref().map(|w| w.load(Relaxed)),
            [1, 1995, 57, 11]
        );
        assert_eq!(
            focus.handler.each_ref().map(|w| w.load(Relaxed)),
            [1, 1995, 4, 12, 0]
        );
        assert_eq!(
            focus.submission.each_ref().map(|w| w.load(Relaxed)),
            [1, 1995, 13]
        );
        assert_eq!(
            latest.handler.each_ref().map(|w| w.load(Relaxed)),
            [3, 2052, 0, 12, 2109]
        );
    }

    #[test]
    fn retains_the_previous_accepted_and_submitted_offsets_during_a_stalled_request() {
        let trace = DataTrace::new();
        let packet = [2, 0xcb, 7, 0, 0, 0xff, 0xff]; // offset 1995, two image bytes
        let Some(first) = arrive(&trace, &packet, 10) else {
            panic!("valid DATA frame")
        };
        trace.handle(first, Ok(()), 11);
        trace.submit(first, 13);
        let next = [2, 0xcd, 7, 0, 0, 0xab];
        let Some(second) = arrive(&trace, &next, 27) else {
            panic!("valid DATA frame")
        };
        assert_eq!(
            trace.arrival.each_ref().map(|w| w.load(Relaxed)),
            [2, 1997, 1, 27]
        );
        assert_eq!(
            trace.handler.each_ref().map(|w| w.load(Relaxed)),
            [1, 1995, 0, 11, 1997]
        );
        assert_eq!(
            trace.submission.each_ref().map(|w| w.load(Relaxed)),
            [1, 1995, 13]
        );
        trace.handle(second, Err(Status::Format), 29);
        assert_eq!(
            trace.handler.each_ref().map(|w| w.load(Relaxed)),
            [2, 1997, 3, 29, 1997]
        );
        assert_eq!(trace.submission[0].load(Relaxed), 1);
        trace.submit(second, 30);
        assert_eq!(
            trace.submission.each_ref().map(|w| w.load(Relaxed)),
            [2, 1997, 30]
        );
    }

    #[test]
    fn skips_control_values_and_saturates_boot_lifetime_counts() {
        let trace = DataTrace::new();
        assert!(arrive(&trace, &[1, 99, 88, 77, 66, 55], 0).is_none());
        assert!(arrive(&trace, &[2, 0, 0], 0).is_none());
        assert_eq!(trace.arrival.each_ref().map(|w| w.load(Relaxed)), [0; 4]);
        trace.arrival[0].store(u32::MAX, Relaxed);
        assert!(arrive(&trace, &[2, 0, 0, 0, 0, 8], 1).is_some());
        assert_eq!(trace.arrival[0].load(Relaxed), u32::MAX);
    }
}
