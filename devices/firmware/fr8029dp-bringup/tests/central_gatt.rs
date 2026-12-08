#![cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]

use fr8029dp_bringup::local_maintenance::{GattPort, GattState, GattWriteError, GattWriteOutcome};

#[test]
fn refuses_unavailable_or_duplicate_writes_and_preserves_uncertain_result() {
    let port = GattPort::new();
    assert_eq!(
        port.queue_write(b"before"),
        Err(GattWriteError::Unavailable)
    );
    let session = port.start().unwrap();
    assert!(port.start().is_none());
    assert_eq!(port.state(), GattState::Opening);
    session.ready();
    port.queue_write(b"first").unwrap();
    assert_eq!(port.queue_write(b"second"), Err(GattWriteError::Busy));
    assert_eq!(session.take_write().unwrap().as_slice(), b"first");
    assert_eq!(port.queue_write(b"second"), Err(GattWriteError::Busy));
    drop(session);
    assert_eq!(port.state(), GattState::Closed);
    assert_eq!(port.write_outcome(), GattWriteOutcome::Uncertain);

    let session = port.start().unwrap();
    session.ready();
    assert!(session.take_write().is_none());
    assert_eq!(port.write_outcome(), GattWriteOutcome::Idle);
    assert_eq!(port.queue_write(&[0; 21]), Err(GattWriteError::TooLong));
    port.queue_write(b"fresh").unwrap();
    assert_eq!(session.take_write().unwrap().as_slice(), b"fresh");
    session.complete_write(GattWriteOutcome::Acknowledged);
    assert_eq!(port.write_outcome(), GattWriteOutcome::Acknowledged);
}

#[test]
fn notifications_are_bounded_and_old_data_is_invalidated_at_disconnect() {
    let port = GattPort::new();
    let session = port.start().unwrap();
    session.ready();
    let first = b"abcdefghijklmnopqrst";
    let second = b"uvwxyz!";
    session.receive(first);
    session.receive(second);
    assert_eq!(port.dropped_notifications(), 0);
    session.receive(b"queue full");
    session.receive(&[0; 21]);
    assert_eq!(port.dropped_notifications(), 2);
    assert_eq!(port.take_notification().unwrap().as_slice(), first);
    session.receive(b"next");
    assert_eq!(port.take_notification().unwrap().as_slice(), second);
    assert_eq!(port.take_notification().unwrap().as_slice(), b"next");
    assert!(port.take_notification().is_none());
    session.receive(b"old link");
    drop(session);
    assert!(port.take_notification().is_none());
    let session = port.start().unwrap();
    session.ready();
    assert_eq!(port.dropped_notifications(), 0);
    port.queue_write(b"unsent").unwrap();
    port.request_close();
    assert!(session.should_close());
    assert!(session.take_write().is_none());
    drop(session);
    assert_eq!(port.write_outcome(), GattWriteOutcome::Cancelled);
}
