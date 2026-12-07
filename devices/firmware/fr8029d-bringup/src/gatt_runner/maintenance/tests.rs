use super::{send_and_drain, until_stop};
use core::{
    cell::Cell,
    future::{Future, pending, poll_fn, ready},
    pin::pin,
    task::{Context, Poll, Waker},
};

mod link;

#[test]
fn stopping_wins_before_dequeueing_a_ready_write() {
    let polled = Cell::new(false);
    let mut stop = pin!(ready(()));
    let mut selected = pin!(until_stop(
        stop.as_mut(),
        poll_fn(|_| {
            polled.set(true);
            Poll::Ready(0x12)
        }),
    ));
    let mut cx = Context::from_waker(Waker::noop());

    assert_eq!(selected.as_mut().poll(&mut cx), Poll::Ready(None));
    assert!(!polled.get());
}

#[test]
fn host_admission_does_not_complete_an_att_response() {
    let acknowledged = Cell::new(false);
    let mut response = pin!(send_and_drain(
        ready(Ok(0x13)),
        poll_fn(|_| {
            if acknowledged.get() {
                Poll::Ready(Ok::<(), ()>(()))
            } else {
                Poll::Pending
            }
        }),
    ));
    let mut cx = Context::from_waker(Waker::noop());

    assert!(response.as_mut().poll(&mut cx).is_pending());
    acknowledged.set(true);
    assert!(matches!(
        response.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Some(0x13)))
    ));
}

#[test]
fn lost_receipt_unblocks_a_pending_host_send() {
    let mut response = pin!(send_and_drain(
        pending::<Result<u8, _>>(),
        ready(Err::<(), ()>(())),
    ));
    let mut cx = Context::from_waker(Waker::noop());

    assert!(matches!(
        response.as_mut().poll(&mut cx),
        Poll::Ready(Ok(None))
    ));
}
