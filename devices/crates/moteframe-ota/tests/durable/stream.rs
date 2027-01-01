//! Protocol, deadlines and uncertain completion.
use super::*;

fn receiving<'a, 'm>(storage: &'a mut Storage<&'m Port>, data: &[u8]) -> Rx<'a, 'm> {
    let mut rx = open(storage, data);
    assert_eq!(drive(&mut rx), Ok(Event::Empty));
    assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
    rx
}

#[test]
fn a_bad_stream_is_terminal_and_never_publishes() {
    let d = payload(8191);
    for cmd in [
        Command::Data(14, &d[..6]),
        Command::Data(0, &d[..15]),
        Command::Data(16, &[3]),
        Command::Data(15, &[]),
        Command::Data(15, &d[..257]),
        Command::Finish,
        Command::Begin,
        Command::Resume(0),
        Command::Data(u32::MAX, &d),
    ] {
        let m = Port::default();
        let mut s = Storage::new(&m);
        let mut rx = receiving(&mut s, &d);
        feed(&mut rx, &d[..15], 0, 15);
        assert_eq!(rx.start(cmd, 0), Err(Error::Order));
        assert_eq!(rx.start(Command::Resume(0), 0), Err(Error::Order));
        assert_eq!(rx.poll(1, true), Poll::Ready(Err(Error::Order)));
        assert_eq!(m.borrow().writes.len(), 0);
    }
}

#[test]
fn busy_calls_never_start_a_second_operation_or_retain_the_callers_slice() {
    let d = payload(257);
    let m = Port::default();
    let mut s = Storage::new(&m);
    let mut rx = receiving(&mut s, &d);
    let mut frame = d[..256].to_vec();
    rx.start(Command::Data(0, &frame), 0).unwrap();
    frame.fill(42);
    assert_eq!(rx.start(Command::Finish, 0), Err(Error::Busy));
    while m.borrow().ticket.is_none() {
        assert_eq!(rx.poll(1, true), Poll::Pending);
    }
    m.borrow_mut().inject = Inject::Busy;
    for _ in 0..12 {
        assert_eq!(rx.poll(1, true), Poll::Pending);
        assert_eq!(rx.start(Command::Data(0, &frame), 0), Err(Error::Busy));
        assert_eq!(rx.progress().verified, 0);
        assert_eq!(m.borrow().writes.len(), 1);
    }
    m.borrow_mut().inject = Inject::None;
    assert_eq!(drive(&mut rx), Ok(Event::Accepted));
    assert_eq!(rx.progress().verified, 256);
    assert_eq!(rx.progress().durable, 0);
    assert_eq!(&m.borrow().bytes[..256], &d[..256]);
    assert_eq!(
        send(&mut rx, Command::Data(256, &[1, 2])),
        Err(Error::Order)
    );
}

#[test]
fn timeout_wrap_and_frozen_clock_do_not_issue_a_command() {
    let d = payload(4096);
    let m = Port::default();
    let mut s = Storage::new(&m);
    for start in [0, u32::MAX - 3] {
        let mut rx = Receiver::open(&mut s, &MAP, pin(&d), 0, LIMITS, start).unwrap();
        assert_eq!(rx.poll(start.wrapping_add(9999), true), Poll::Pending);
        assert_eq!(
            rx.poll(start.wrapping_add(10000), true),
            Poll::Ready(Err(Error::Timeout))
        );
    }
    let mut rx =
        Receiver::open(&mut s, &MAP, pin(&d), 0, Limits { ticks: 1, polls: 2 }, 0).unwrap();
    m.borrow_mut().inject = Inject::Block;
    assert_eq!(rx.poll(0, true), Poll::Pending);
    assert_eq!(rx.poll(0, true), Poll::Pending);
    assert_eq!(rx.poll(0, true), Poll::Ready(Err(Error::Timeout)));
    assert_eq!(m.borrow().writes.len(), 0);
    assert!(s.suspect().is_none());
}

#[test]
fn authorization_and_admission_refusal_are_distinct_from_ambiguous_submission() {
    let d = payload(5000);
    for (inject, error, issued) in [
        (Inject::Deny, Error::Revoked, 0),
        (Inject::Refuse, Error::Media, 0),
        (Inject::FailRead, Error::Media, 0),
        (Inject::Lost, Error::Uncertain, 1),
    ] {
        let m = Port::default();
        let mut s = Storage::new(&m);
        let mut rx = receiving(&mut s, &d);
        m.borrow_mut().inject = inject;
        assert_eq!(send(&mut rx, Command::Data(0, &d[..256])), Err(error));
        assert_eq!(rx.progress().durable, 0);
        assert_eq!(m.borrow().writes.len(), issued);
        assert_eq!(s.suspect().is_some(), issued == 1);
    }
    let m = Port::default();
    let mut s = Storage::new(&m);
    let mut rx = receiving(&mut s, &d);
    rx.start(Command::Data(0, &d[..256]), 0).unwrap();
    assert_eq!(rx.poll(0, false), Poll::Ready(Err(Error::Revoked)));
    assert_eq!(m.borrow().writes.len(), 0);
    assert!(s.suspect().is_none());
}

#[test]
fn issue_is_irreversible_even_on_drop_timeout_revocation_or_late_completion() {
    let d = payload(5000);
    for (inject, authorized, now, expected) in [
        (Inject::None, false, 1, Error::Revoked),
        (Inject::Deny, true, 1, Error::Revoked),
        (Inject::Late, true, 1, Error::Stale),
        (Inject::Busy, true, 10000, Error::Timeout),
        (Inject::FailRead, true, 1, Error::Media),
        (Inject::None, true, 1, Error::Uncertain),
        (Inject::Corrupt, true, 1, Error::Verify),
        (Inject::FailedPoll, true, 1, Error::Uncertain),
    ] {
        let m = Port::default();
        let mut s = Storage::new(&m);
        {
            let mut rx = receiving(&mut s, &d);
            rx.start(Command::Data(0, &d[..256]), 0).unwrap();
            while m.borrow().ticket.is_none() {
                assert_eq!(rx.poll(1, true), Poll::Pending);
            }
            m.borrow_mut().inject = inject;
            if inject == Inject::Corrupt {
                m.borrow_mut().bytes[0x2_0000] ^= 1;
            }
            if inject == Inject::FailRead || inject == Inject::Corrupt {
                assert_eq!(rx.poll(1, true), Poll::Pending);
            }
            if !authorized || inject != Inject::None {
                assert_eq!(rx.poll(now, authorized), Poll::Ready(Err(expected)));
                assert_eq!(rx.start(Command::Begin, 0), Err(expected));
            }
        }
        let suspect = s.suspect().unwrap();
        assert_eq!(suspect.cause, expected);
        assert_eq!(suspect.address, LOG);
        assert_eq!(suspect.operation, Operation::Program);
        assert!(matches!(
            Receiver::open(&mut s, &MAP, pin(&d), 7, LIMITS, 0),
            Err(Error::Uncertain)
        ));
        assert_eq!(m.borrow().writes.len(), 1);
    }
}

#[test]
fn erase_and_program_overlap_every_possible_command_cut() {
    let d = payload(4097);
    // Offset-zero body/marker, erase, sixteen pages, then erase/body/marker.
    // Lose the receiver at each ticket before its first acknowledgement.
    for step in 1..=22 {
        let m = Port::default();
        let mut s = Storage::new(&m);
        {
            let mut rx = receiving(&mut s, &d);
            'data: for start in (0..4096).step_by(256) {
                rx.start(
                    Command::Data(u32::try_from(start).unwrap(), &d[start..start + 256]),
                    0,
                )
                .unwrap();
                loop {
                    match rx.poll(1, true) {
                        Poll::Pending => {
                            if m.borrow().writes.len() == step {
                                break 'data;
                            }
                        }
                        Poll::Ready(Ok(Event::Accepted)) => break,
                        other @ Poll::Ready(_) => panic!("{other:?}"),
                    }
                }
            }
            assert_eq!(rx.progress().durable, 0);
        }
        assert_eq!(m.borrow().writes.len(), step);
        assert!(s.suspect().is_some());
        assert!(matches!(
            Receiver::open(&mut s, &MAP, pin(&d), 7, LIMITS, 0),
            Err(Error::Uncertain)
        ));
    }
}

#[test]
fn uncertain_standalone_reads_lock_the_owner_even_when_no_write_is_pending() {
    let d = payload(4500);
    for skip in [0, 32] {
        let m = Port::default();
        let mut s = Storage::new(&m);
        if skip > 0 {
            let mut rx = receiving(&mut s, &d);
            feed(&mut rx, &d[..4096], 0, 256);
        }
        let mut rx = open(&mut s, &d);
        for _ in 0..skip {
            assert_eq!(rx.poll(1, true), Poll::Pending);
        }
        m.borrow_mut().inject = Inject::UnknownRead;
        assert_eq!(rx.poll(2, true), Poll::Ready(Err(Error::Uncertain)));
        assert_eq!(rx.poll(3, false), Poll::Ready(Err(Error::Uncertain)));
        let calls = m.borrow().calls;
        assert!(matches!(
            Receiver::open(&mut s, &MAP, pin(&d), 7, LIMITS, 0),
            Err(Error::Uncertain)
        ));
        assert_eq!(m.borrow().calls, calls);
        let suspect = s.suspect().unwrap();
        assert_eq!(suspect.address, if skip == 0 { LOG } else { STAGE });
        assert_eq!(suspect.operation, Operation::Read);
        assert_eq!(suspect.bytes, 256);
        assert_eq!(suspect.cause, Error::Uncertain);
    }
}

#[test]
fn an_unissued_read_can_be_abandoned_revoked_or_timed_out() {
    let d = payload(4500);
    for end in [
        None,
        Some((1, false, Error::Revoked)),
        Some((10000, true, Error::Timeout)),
    ] {
        let m = Port::default();
        let mut s = Storage::new(&m);
        {
            let mut rx = open(&mut s, &d);
            m.borrow_mut().inject = Inject::Block;
            assert_eq!(rx.poll(1, true), Poll::Pending);
            if let Some((tick, grant, error)) = end {
                assert_eq!(rx.poll(tick, grant), Poll::Ready(Err(error)));
            }
        }
        assert_eq!(m.borrow().calls, 1);
        assert!(s.suspect().is_none());
        m.borrow_mut().inject = Inject::None;
        assert_eq!(drive(&mut open(&mut s, &d)), Ok(Event::Empty));
        assert_eq!(m.borrow().writes.len(), 0);
    }
}

#[test]
fn delayed_notification_from_a_cannot_end_or_abort_b() {
    let d = payload(4500);
    let m = Port::default();
    let mut s = Storage::new(&m);
    {
        let mut a = receiving(&mut s, &d);
        feed(&mut a, &d[..4096], 0, 256);
    }
    let mut b = open(&mut s, &d);
    assert_eq!(drive(&mut b), Ok(Event::ResumeAt(4096)));
    assert_eq!(send(&mut b, Command::Resume(4096)), Ok(Event::Receiving));
    b.start(Command::Data(4096, &d[4096..4352]), 0).unwrap();
    while m.borrow().ticket.is_none() {
        assert_eq!(b.poll(1, true), Poll::Pending);
    }
    let ticket = m.borrow().ticket;
    let written = m.borrow().writes.len();
    m.borrow_mut().inject = Inject::Historical;
    assert_eq!(b.poll(1, true), Poll::Pending);
    assert_eq!(m.borrow().ticket, ticket);
    assert_eq!(m.borrow().writes.len(), written);
    assert_eq!(b.progress().verified, 4096);
    m.borrow_mut().inject = Inject::None;
    assert_eq!(drive(&mut b), Ok(Event::Accepted));
    assert_eq!(m.borrow().writes.len(), written + 1);
    assert_eq!(b.progress().verified, 4352);
    feed(&mut b, &d[4352..], 4352, 148);
    assert_eq!(send(&mut b, Command::Finish), Ok(Event::Verified));
}

#[test]
fn diagnostic_output_does_not_expose_release_identity_or_data() {
    let bytes = [49; 10];
    let m = Port::default();
    let mut s = Storage::new(&m);
    let d = payload(512);
    let release = pin(&d);
    let mut rx = open(&mut s, &d);
    assert_eq!(drive(&mut rx), Ok(Event::Empty));
    let cmd = Command::Data(0, &bytes);
    let mutation = Mutation::Program(&bytes);
    let text = format!("{cmd:?} {mutation:?} {release:?} {rx:?}");
    assert!(!text.contains("[49") && !text.contains("[81") && !text.contains("Model"));
}
