// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Snapshot, cancellation and event backpressure regressions.
#![allow(clippy::unwrap_used)]

use core::num::NonZeroU32;
use moteframe_input::{
    Direction, EventQueue, InputError, Point, TouchConfig, TouchEvent, TouchReading, TouchTracker,
};

const START: Point = Point { x: 4, y: 5 };
const JITTER: Point = Point { x: 5, y: 5 };
const RIGHT: Point = Point { x: 20, y: 5 };

fn tracker() -> TouchTracker {
    TouchTracker::new(TouchConfig::new(32, 16, 1, 4, 100).unwrap())
}

fn timed_tracker() -> TouchTracker {
    TouchTracker::with_report_timeout(
        TouchConfig::new(32, 16, 1, 4, 100).unwrap(),
        NonZeroU32::new(50).unwrap(),
    )
}

#[test]
fn polling_does_not_refresh_a_sample_and_cancels_at_the_exact_deadline() {
    let mut touch = timed_tracker();
    let mut events = EventQueue::<_, 4>::new();
    touch
        .observe(TouchReading::Released, 0, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Contact(START), 1, &mut events)
        .unwrap();
    for now in [20, 40, 50] {
        touch.poll_report_timeout(now, &mut events).unwrap();
        assert_eq!(events.pop(), None);
    }
    assert_eq!(
        touch.observe(TouchReading::Contact(START), 49, &mut events),
        Err(InputError::ClockRegression)
    );
    touch.poll_report_timeout(51, &mut events).unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    touch
        .observe(TouchReading::Contact(RIGHT), 52, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 53, &mut events)
        .unwrap();
    assert_eq!(events.pop(), None);
    touch
        .observe(TouchReading::Contact(START), 54, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 55, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
}

#[test]
fn late_release_cancels_even_if_only_touch_reads_poll_the_tracker() {
    let mut touch = timed_tracker();
    let mut events = EventQueue::<_, 2>::new();
    touch
        .observe(TouchReading::Released, 10, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Contact(START), 11, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 61, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);
    touch
        .observe(TouchReading::Contact(RIGHT), 62, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 63, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Tap(RIGHT)));
}

#[test]
fn report_timeout_preserves_pending_cancellation_when_queue_is_full() {
    let mut touch = timed_tracker();
    let mut events = EventQueue::<_, 1>::new();
    for (reading, now) in [
        (TouchReading::Released, 0),
        (TouchReading::Contact(START), 1),
        (TouchReading::Released, 2),
        (TouchReading::Contact(START), 3),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    assert_eq!(
        touch.poll_report_timeout(53, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(
        touch.observe(TouchReading::Released, 54, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
    assert_eq!(
        touch.poll_report_timeout(52, &mut events),
        Err(InputError::ClockRegression)
    );
    touch
        .observe(TouchReading::Released, 54, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);
}

#[test]
fn fresh_contact_reports_can_still_produce_a_hold() {
    let mut touch = timed_tracker();
    let mut events = EventQueue::<_, 2>::new();
    touch
        .observe(TouchReading::Released, 0, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Contact(START), 1, &mut events)
        .unwrap();
    for at in [41, 81] {
        touch
            .observe(TouchReading::Contact(JITTER), at, &mut events)
            .unwrap();
    }
    touch.poll_report_timeout(101, &mut events).unwrap();
    assert_eq!(events.pop(), None);
    touch
        .observe(TouchReading::Contact(JITTER), 101, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Held(START)));
}

#[test]
fn lost_contact_requires_an_idle_reading_before_fresh_touch() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 4>::new();
    for (reading, now) in [
        (TouchReading::Released, 1),
        (TouchReading::Contact(START), 2),
        (TouchReading::Contact(RIGHT), 3),
        (TouchReading::Unreliable, 4),
        (TouchReading::Unreliable, 5),
        (TouchReading::Contact(RIGHT), 1000),
        (TouchReading::Released, 1001),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);

    touch
        .observe(TouchReading::Contact(START), 1002, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 1003, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
}

#[test]
fn out_of_bounds_contact_cancels_the_old_gesture_before_release() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 2>::new();
    let invalid = TouchReading::Contact(Point { x: 32, y: 0 });
    touch
        .observe(TouchReading::Released, 0, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Contact(START), 1, &mut events)
        .unwrap();
    assert_eq!(
        touch.observe(invalid, 2, &mut events),
        Err(InputError::OutOfBounds)
    );
    touch
        .observe(TouchReading::Contact(RIGHT), 3, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 4, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);

    touch
        .observe(TouchReading::Contact(RIGHT), 5, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 6, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Tap(RIGHT)));
}

#[test]
fn out_of_bounds_contact_while_queue_is_full_latches_cancellation() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 1>::new();
    for (reading, now) in [
        (TouchReading::Released, 0),
        (TouchReading::Contact(START), 1),
        (TouchReading::Released, 2),
        (TouchReading::Contact(RIGHT), 3),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    let invalid = TouchReading::Contact(Point { x: 0, y: 16 });
    assert_eq!(
        touch.observe(invalid, 4, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(
        touch.observe(TouchReading::Released, 5, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
    touch
        .observe(TouchReading::Released, 5, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);
}

#[test]
fn queued_event_blocks_cancellation_without_ending_as_a_tap() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 1>::new();
    for (reading, now) in [
        (TouchReading::Released, 1),
        (TouchReading::Contact(START), 2),
        (TouchReading::Released, 3),
        (TouchReading::Contact(START), 4),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    assert_eq!(
        touch.observe(TouchReading::Unreliable, 10, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(
        touch.observe(TouchReading::Released, 11, &mut events),
        Err(InputError::Full)
    );
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
    assert_eq!(
        touch.observe(TouchReading::Released, 9, &mut events),
        Err(InputError::ClockRegression)
    );
    touch
        .observe(TouchReading::Released, 11, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);

    touch
        .observe(TouchReading::Contact(START), 12, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Contact(RIGHT), 13, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 14, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Swipe(Direction::Right)));
}

#[test]
fn startup_requires_release_and_rejects_clock_regression() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 4>::new();
    touch
        .observe(TouchReading::Contact(START), 1, &mut events)
        .unwrap();
    touch
        .observe(TouchReading::Released, 2, &mut events)
        .unwrap();
    assert_eq!(events.pop(), None);
    touch
        .observe(TouchReading::Contact(START), 3, &mut events)
        .unwrap();
    assert_eq!(
        touch.observe(TouchReading::Unreliable, 2, &mut events),
        Err(InputError::ClockRegression)
    );
    touch
        .observe(TouchReading::Unreliable, 4, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Cancelled));
    assert_eq!(events.pop(), None);
}

#[test]
fn long_press_is_reported_on_time_despite_small_coordinate_changes() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 4>::new();
    for (reading, now) in [
        (TouchReading::Released, 0),
        (TouchReading::Contact(START), 1),
        (TouchReading::Contact(START), 100),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    assert_eq!(events.pop(), None);
    touch
        .observe(TouchReading::Contact(JITTER), 101, &mut events)
        .unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Held(START)));
    touch
        .observe(TouchReading::Released, 102, &mut events)
        .unwrap();
    assert_eq!(events.pop(), None);
}

#[test]
fn full_queue_retains_pending_hold_for_a_retry() {
    let mut touch = tracker();
    let mut events = EventQueue::<_, 1>::new();
    for (reading, now) in [
        (TouchReading::Released, 1),
        (TouchReading::Contact(START), 2),
        (TouchReading::Released, 3),
        (TouchReading::Contact(START), 4),
    ] {
        touch.observe(reading, now, &mut events).unwrap();
    }
    let hold = TouchReading::Contact(JITTER);
    assert_eq!(touch.observe(hold, 104, &mut events), Err(InputError::Full));
    assert_eq!(events.pop(), Some(TouchEvent::Tap(START)));
    touch.observe(hold, 104, &mut events).unwrap();
    assert_eq!(events.pop(), Some(TouchEvent::Held(START)));
    touch
        .observe(TouchReading::Released, 105, &mut events)
        .unwrap();
    assert_eq!(events.pop(), None);
}
