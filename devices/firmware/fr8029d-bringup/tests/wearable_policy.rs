//! The commissioned installation and bench battery data come from the board profile.
#![cfg(feature = "wearable-product-ota")]
#[path = "../src/wearable_data_trace.rs"]
mod wearable_data_trace;
#[path = "../src/wearable_policy.rs"]
mod wearable_policy;
use moteframe_wearable_protocol::{
    Status,
    business::{BusinessBackend, DeviceRequest},
    endpoint::{Grant, Product},
};
use wearable_policy::BoardPolicy;

#[test]
fn bounds_battery_source_and_limits_upgrade_to_commissioned_installation() {
    let upgrade = [0x21; 16];
    let ordinary = [0x22; 16];
    let mut board = BoardPolicy::new(upgrade, None);
    assert!(!board.permitted(&ordinary, Grant::Upgrade));
    assert!(board.permitted(&upgrade, Grant::Upgrade));
    assert!(!board.permitted(&upgrade, Grant::Factory));
    let mut out = [0; 16];
    assert_eq!(
        board.device(DeviceRequest::Battery, &mut out),
        Err(Status::Unavailable)
    );
    let mut board = BoardPolicy::new(upgrade, Some((101, false)));
    assert_eq!(
        board.device(DeviceRequest::Battery, &mut out),
        Err(Status::Unavailable)
    );
    let mut board = BoardPolicy::new(upgrade, Some((80, false)));
    assert_eq!(board.device(DeviceRequest::Battery, &mut out), Ok(2));
    assert_eq!(&out[..2], &[80, 0]);
    board.end_session();
    assert!(board.take_suspension());
    assert!(!board.take_suspension());
}

#[test]
fn retains_a_pending_att_request_and_checks_admission_on_each_poll() {
    use core::task::Poll;
    use moteframe_wearable_protocol::ota::OtaFrame;
    use wearable_policy::{OtaObservation as O, poll_ota};

    let mut events = Vec::new();
    let begin = || {
        Ok(OtaFrame::Begin {
            length: 4096,
            crc32: 0,
        })
    };
    assert_eq!(
        poll_ota(begin(), || Poll::Pending, |o| events.push(o)),
        Poll::Pending
    );
    assert!(events.is_empty());
    assert_eq!(
        poll_ota(
            Err(Status::Forbidden),
            || panic!("revoked request reached storage"),
            |o| events.push(o)
        ),
        Poll::Ready(Err(Status::Forbidden))
    );
    assert_eq!(events, [O::UpgradeDenied]);
    assert_eq!(
        poll_ota(
            begin(),
            || Poll::Ready(Err(Status::Unavailable)),
            |o| events.push(o)
        ),
        Poll::Ready(Err(Status::Unavailable))
    );
    assert_eq!(events, [O::UpgradeDenied]);
    assert_eq!(
        poll_ota(begin(), || Poll::Ready(Ok(())), |o| events.push(o)),
        Poll::Ready(Ok(()))
    );
    assert_eq!(events, [O::UpgradeDenied, O::BeginAccepted]);
}

#[test]
fn counts_authorization_denials_and_only_acknowledged_begin_or_finish() {
    use core::task::Poll;
    use moteframe_wearable_protocol::ota::OtaFrame;
    use wearable_policy::{OtaObservation as O, poll_ota};
    let begin = || OtaFrame::Begin {
        length: 16,
        crc32: 0,
    };
    let mut observations = Vec::new();
    let mut observe = |o| observations.push(o);
    assert_eq!(
        poll_ota(
            Err(Status::Unauthenticated),
            || panic!("guest reached storage"),
            &mut observe
        ),
        Poll::Ready(Err(Status::Unauthenticated))
    );
    assert_eq!(
        poll_ota(
            Err(Status::Forbidden),
            || panic!("ungranted installation reached storage"),
            &mut observe
        ),
        Poll::Ready(Err(Status::Forbidden))
    );
    assert_eq!(
        poll_ota(
            Ok(begin()),
            || Poll::Ready(Err(Status::Format)),
            &mut observe
        ),
        Poll::Ready(Err(Status::Format))
    );
    assert_eq!(
        poll_ota(Ok(begin()), || Poll::Ready(Ok(())), &mut observe),
        Poll::Ready(Ok(()))
    );
    assert_eq!(
        poll_ota(
            Ok(OtaFrame::Finish),
            || Poll::Ready(Err(Status::Format)),
            &mut observe
        ),
        Poll::Ready(Err(Status::Format))
    );
    assert_eq!(
        poll_ota(Ok(OtaFrame::Finish), || Poll::Ready(Ok(())), &mut observe),
        Poll::Ready(Ok(()))
    );
    assert_eq!(
        observations,
        [
            O::GuestDenied,
            O::UpgradeDenied,
            O::BeginAccepted,
            O::FinishAccepted
        ]
    );
}
