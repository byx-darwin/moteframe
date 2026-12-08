#![cfg(feature = "ble-service-timing")]

use fr8029dp_bringup::service_timing::{ServiceTiming, Status};

#[test]
fn includes_window_edges_and_uses_an_inclusive_limit() {
    let mut timing = ServiceTiming::new(100);
    timing.poll(120);
    timing.poll(138);
    let at_limit = timing.report(158, 20);
    assert_eq!(at_limit.polls, 2);
    assert_eq!(at_limit.max_gap_us, 20);
    assert_eq!(at_limit.status, Status::WithinBudget);

    let late = timing.report(159, 20);
    assert_eq!(late.max_gap_us, 21);
    assert_eq!(late.status, Status::Exceeded);

    let mut initial = ServiceTiming::new(100);
    initial.poll(125);
    initial.poll(127);
    assert_eq!(initial.report(128, 20).status, Status::Exceeded);
}

#[test]
fn needs_polls_and_valid_elapsed_time_even_without_a_limit() {
    let mut timing = ServiceTiming::new(100);
    assert_eq!(timing.report(110, 10).status, Status::Unavailable);
    timing.poll(100);
    assert_eq!(timing.report(100, 10).status, Status::Unavailable);
    timing.poll(101);
    assert_eq!(timing.report(102, 0).status, Status::Measured);
    timing.poll(100);
    assert_eq!(timing.report(120, 10).status, Status::Unavailable);
}

#[test]
fn overflow_is_exceeded_and_explicit_clock_failure_invalidates_the_window() {
    let mut timing = ServiceTiming::new(0);
    timing.poll(1);
    let saturated = timing.report(u64::from(u32::MAX) + 2, u32::MAX);
    assert_eq!(saturated.max_gap_us, u32::MAX);
    assert_eq!(saturated.status, Status::Exceeded);

    assert_eq!(timing.report(0, 50).status, Status::Unavailable);
    timing.invalidate();
    assert_eq!(timing.report(2, 50).status, Status::Unavailable);
}
