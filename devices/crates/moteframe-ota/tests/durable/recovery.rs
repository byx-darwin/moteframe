//! Pre-reconciled NOR byte snapshots. Never use these fixtures to unlock a live owner.
use super::*;
use moteframe_ota::crc_update;
const A: usize = (LOG - STAGE) as usize;
const B: usize = A + 4096;

fn staged(d: &[u8], count: usize, finish: bool) -> Model {
    let port = Port::default();
    let mut s = Storage::new(&port);
    {
        let mut rx = open(&mut s, d);
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &d[..count], 0, 239);
        if finish {
            assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
        }
    }
    assert!(s.suspect().is_none());
    port.0.into_inner()
}

fn recover(model: &Model, d: &[u8]) -> Result<Event, Error> {
    let m = Port(RefCell::new(model.clone()));
    let mut s = Storage::new(&m);
    let result = drive(&mut open(&mut s, d));
    assert_eq!(m.borrow().writes, model.writes);
    assert_eq!(m.borrow().bytes, model.bytes);
    result
}

#[test]
fn every_body_and_marker_prefix_selects_only_committed_progress() {
    let d = payload(8193);
    let second = staged(&d, 4500, false);
    let body = second
        .writes
        .iter()
        .find(|&&(a, _)| a == LOG + 4096)
        .unwrap()
        .1;
    let body = second
        .writes
        .iter()
        .find(|&&(a, n)| a == LOG + 4096 && n < body)
        .unwrap()
        .1;
    assert_eq!(body, 84);
    // Simulate a new, independently reconciled owner after each torn write.
    for cut in 0..=body {
        let mut f = second.clone();
        f.bytes[B + cut..B + 4096].fill(0xff);
        assert_eq!(recover(&f, &d), Ok(Event::ResumeAt(0)));
        f.bytes[A..B].fill(0xff);
        assert_eq!(
            recover(&f, &d),
            if cut == 0 {
                Ok(Event::Empty)
            } else {
                Err(Error::Dirty)
            }
        );
    }
    for cut in 0..=8 {
        let mut f = second.clone();
        f.bytes[B + 256 + cut..B + 264].fill(0xff);
        assert_eq!(
            recover(&f, &d),
            Ok(Event::ResumeAt(if cut == 8 { 4096 } else { 0 }))
        );
    }
    let done = staged(&d, d.len(), true);
    for cut in 0..=8 {
        let mut f = done.clone();
        f.bytes[B + 256 + cut..B + 264].fill(0xff);
        assert_eq!(
            recover(&f, &d),
            Ok(if cut == 8 {
                Event::Verified
            } else {
                Event::ResumeAt(8192)
            })
        );
    }
}

fn seal(m: &mut Model, at: usize, generation: u32) {
    m.bytes[at + 4..at + 8].copy_from_slice(&generation.to_le_bytes());
    let crc = (!crc_update(u32::MAX, &m.bytes[at..at + 80])).to_le_bytes();
    m.bytes[at + 80..at + 84].copy_from_slice(&crc);
    m.bytes[at + 256..at + 260].copy_from_slice(&crc);
}

#[test]
fn generation_wrap_conflict_foreign_and_dirty_media_fail_closed() {
    let d = payload(4500);
    let mut f = staged(&d, 4200, false);
    seal(&mut f, A, u32::MAX);
    seal(&mut f, B, 0);
    assert_eq!(recover(&f, &d), Ok(Event::ResumeAt(4096)));
    for generation in [0x7fff_ffff, u32::MAX, 0xffff_fffe] {
        seal(&mut f, B, generation);
        assert_eq!(recover(&f, &d), Err(Error::Conflict));
    }
    f.bytes[B + 8] ^= 1;
    seal(&mut f, B, 0);
    assert_eq!(recover(&f, &d), Err(Error::Conflict));
    f.bytes[B + 8] ^= 1;
    assert_eq!(recover(&f, &d), Err(Error::Dirty));
    f.bytes[A..].fill(0xff);
    f.bytes[B + 4095] = 0;
    assert_eq!(recover(&f, &d), Err(Error::Dirty));
    f.inject = Inject::FailRead;
    assert_eq!(recover(&f, &d), Err(Error::Media));
}

#[test]
fn a_valid_record_is_not_proof_of_a_valid_prefix_or_authorization() {
    let d = payload(9001);
    let f = staged(&d, 4700, false);
    let mut wrong = d.clone();
    wrong[8000] ^= 1;
    assert_eq!(recover(&f, &wrong), Err(Error::Identity));
    for offset in [196, 4095] {
        let mut bad = f.clone();
        bad.bytes[offset] ^= 1;
        assert_eq!(recover(&bad, &d), Err(Error::Verify));
    }
    let mut bad = f.clone();
    bad.bytes[B + 40..B + 44].copy_from_slice(&4097_u32.to_le_bytes());
    seal(&mut bad, B, 2);
    assert_eq!(recover(&bad, &d), Err(Error::Dirty));
    let m = Port(RefCell::new(f.clone()));
    let mut s = Storage::new(&m);
    for (identity, seq) in [([0x52; 32], 8), ([0x51; 32], 9)] {
        let mut rx = Receiver::open(
            &mut s,
            &MAP,
            Release::pinned(identity, seq, RUN, manifest(&d).unwrap()),
            7,
            LIMITS,
            0,
        )
        .unwrap();
        assert_eq!(drive(&mut rx), Err(Error::Identity));
    }
    let changed = Layout {
        ram: 0x2000_0000..0x2002_0000,
        ..MAP
    };
    let mut rx = Receiver::open(&mut s, &changed, pin(&d), 7, LIMITS, 0).unwrap();
    assert_eq!(drive(&mut rx), Err(Error::Identity));
    assert_eq!(m.borrow().writes, f.writes);
}

#[test]
fn commit_rechecks_the_predecessor_before_an_erase() {
    let d = payload(4510);
    let f = staged(&d, 4096, false);
    let m = Port(RefCell::new(f));
    let mut s = Storage::new(&m);
    let mut rx = open(&mut s, &d);
    assert_eq!(drive(&mut rx), Ok(Event::ResumeAt(4096)));
    assert_eq!(send(&mut rx, Command::Resume(4096)), Ok(Event::Receiving));
    feed(&mut rx, &d[4096..], 4096, 256);
    seal(&mut m.borrow_mut(), B, 123);
    let old = m.borrow().writes.len();
    assert_eq!(send(&mut rx, Command::Finish), Err(Error::Stale));
    assert_eq!(m.borrow().writes.len(), old);
}

#[test]
fn a_read_failure_after_marker_commit_requires_read_only_reconciliation() {
    let d = payload(8192);
    let m = Port::default();
    let mut s = Storage::new(&m);
    let calls;
    {
        let mut rx = open(&mut s, &d);
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &d, 0, 256);
        rx.start(Command::Finish, 0).unwrap();
        for _ in 0..200 {
            assert_eq!(rx.poll(1, true), Poll::Pending);
            if m.borrow().writes.last() == Some(&(LOG + 256, 8)) && m.borrow().ticket.is_some() {
                break;
            }
        }
        assert!(m.borrow().ticket.is_some());
        assert_eq!(rx.poll(1, true), Poll::Pending);
        assert_eq!(rx.poll(1, true), Poll::Pending);
        calls = m.borrow().writes.len();
        m.borrow_mut().inject = Inject::FailRead;
        assert_eq!(rx.poll(1, true), Poll::Ready(Err(Error::Media)));
        assert_eq!(rx.progress().durable, 4096);
    }
    m.borrow_mut().inject = Inject::None;
    let mut rx = open(&mut s, &d);
    assert_eq!(drive(&mut rx), Ok(Event::Verified));
    assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
    assert_eq!(m.borrow().writes.len(), calls);
}

#[test]
fn every_reconciled_erase_prefix_keeps_the_other_checkpoint() {
    let d = payload(8200);
    // Phase 2 cuts erase a prefix. Each fixture models new admission only
    // after independent reconciliation, never a retry on the faulted owner.
    for (count, stale) in [(4096_usize, A), (8192, B)] {
        let mut f = staged(&d, count, false);
        for cut in 0..=4096 {
            // An erased byte is unchanged by erasure. Re-run the full
            // receiver for every distinct state across all 4097 cuts.
            if cut != 0 && core::mem::replace(&mut f.bytes[stale + cut - 1], 0xff) == 0xff {
                continue;
            }
            let offset = u32::try_from(count).unwrap();
            assert_eq!(recover(&f, &d), Ok(Event::ResumeAt(offset)), "erased {cut}");
        }
    }
}

#[test]
fn a_consistent_but_wrong_download_prefix_never_authorizes_publication() {
    let d = payload(4097);
    let mut forged = d.clone();
    forged[200] ^= 1;
    let m = Port::default();
    let mut s = Storage::new(&m);
    {
        let mut rx = open(&mut s, &d);
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &forged, 0, 193);
        let count = m.borrow().writes.len();
        assert_eq!(send(&mut rx, Command::Finish), Err(Error::Verify));
        assert_eq!(m.borrow().writes.len(), count);
    }
    // Resume proves continuity only. Discarding the journal and starting
    // from zero requires a separate decision by the maintenance owner.
    let mut rx = open(&mut s, &d);
    assert_eq!(drive(&mut rx), Ok(Event::ResumeAt(4096)));
    assert_eq!(send(&mut rx, Command::Resume(4096)), Ok(Event::Receiving));
    feed(&mut rx, &d[4096..], 4096, 1);
    assert_eq!(send(&mut rx, Command::Finish), Err(Error::Verify));
    assert_eq!(rx.progress().durable, 4096);
}

#[test]
fn every_reset_between_commands_retains_only_a_verified_prefix() {
    let d = payload(4097);
    let m = Port::default();
    let mut s = Storage::new(&m);
    let mut rx = open(&mut s, &d);
    assert_eq!(drive(&mut rx), Ok(Event::Empty));
    assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
    let mut checks = 0;
    for i in 0..=17 {
        let cmd = if i == 17 {
            Command::Finish
        } else {
            let offset = i * 256;
            Command::Data(
                offset,
                &d[offset as usize..d.len().min(offset as usize + 256)],
            )
        };
        rx.start(cmd, 0).unwrap();
        for _ in 0..200 {
            let done = rx.poll(1, true);
            // No new owner for an ambiguous ticket. The in-flight tests cover those.
            if m.borrow().ticket.is_none() {
                let b = m.borrow();
                let expected = if b.bytes[A + 76] == 1 && b.bytes[A + 260..A + 264] == *b"MFJC" {
                    Ok(Event::Verified)
                } else if b.bytes[B + 260..B + 264] == *b"MFJC" {
                    Ok(Event::ResumeAt(4096))
                } else if b.bytes[A + 260..A + 264] == *b"MFJC" {
                    Ok(Event::ResumeAt(0))
                } else if b.bytes[A..].iter().all(|&x| x == 0xff) {
                    Ok(Event::Empty)
                } else {
                    Err(Error::Dirty)
                };
                assert_eq!(recover(&b, &d), expected);
                checks += 1;
            }
            if let Poll::Ready(result) = done {
                assert!(result.is_ok());
                break;
            }
        }
    }
    assert!(checks > 200);
    assert_eq!(rx.progress().durable, 4097);
}
