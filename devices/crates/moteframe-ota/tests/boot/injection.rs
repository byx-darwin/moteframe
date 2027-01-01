use super::*;

fn staged() -> Fixture {
    let f = Fixture::new();
    f.provision();
    f.receive();
    f.nor.restore(f.nor.snapshot());
    f
}

#[test]
fn invalid_proofs_prefix_records_and_source_data_never_reach_first_erase() {
    let f = staged();
    let base = f.nor.snapshot();
    for (offset, err) in [
        (A + 300, Error::Verify),
        (APP + 300, Error::Verify),
        (B + 300, Error::Verify),
        (B + 4300, Error::Verify),
        (MAP.proofs[0] + 90, Error::Identity),
        (MAP.proofs[1] + 90, Error::Identity),
        (MAP.proofs[1] + 22, Error::Identity),
        (MAP.proofs[0] + 32, Error::Identity),
        (MAP.receive_log[0] + 50, Error::Dirty),
        (LOG + 55, Error::Dirty),
        (LOG + 260, Error::Dirty),
    ] {
        f.nor.restore(base.clone());
        f.nor.flip(offset);
        assert_eq!(f.run(Request::Install(1)), Err(err), "offset {offset}");
        assert_eq!(f.nor.count(), 0);
    }
    f.nor.restore(base);
    // Remove only the final marker. Offset checkpoints cannot authorize boot.
    let latest = MAP
        .receive_log
        .into_iter()
        .max_by_key(|a| {
            let i = *a as usize + 4;
            u32::from_le_bytes(f.nor.snapshot()[i..i + 4].try_into().unwrap())
        })
        .unwrap();
    f.nor.flip(latest + 260);
    assert_eq!(f.run(Request::Install(1)), Err(Error::Identity));
    assert_eq!(f.nor.count(), 0);
}

#[test]
fn new_and_old_admissions_reject_wrong_identity_or_trust_before_mutation() {
    let f = staged();
    for p in [
        Preconditions {
            authenticated_loader: false,
            ..PRE
        },
        Preconditions {
            protected_state: false,
            ..PRE
        },
        Preconditions {
            exclusive_medium: false,
            ..PRE
        },
    ] {
        assert_eq!(
            f.with(
                Trust {
                    prerequisites: p,
                    ..f.auth()
                },
                Request::PowerOn
            ),
            Err(Error::Revoked)
        );
    }
    assert_eq!(f.nor.calls(), 0);
    let (wrong, _) = sign(&f.key, &f.policy, 0, 7, &f.new);
    let (same_seq, _) = sign(&f.key, &f.policy, 1, 7, &f.new);
    let (other, _) = sign(&f.key, &f.policy, 1, 8, &f.old);
    let other_key = SigningKey::from_slice(&[8; 32]).unwrap();
    for auth in [
        Trust {
            confirmed: wrong,
            ..f.auth()
        },
        Trust {
            approved: Some(same_seq),
            ..f.auth()
        },
        Trust {
            approved: Some(other),
            ..f.auth()
        },
        Trust {
            key: other_key.verifying_key(),
            ..f.auth()
        },
    ] {
        assert_eq!(f.with(auth, Request::Install(1)), Err(Error::Identity));
    }
    for p in [
        Policy {
            roles: [false, true],
            ..f.policy.clone()
        },
        Policy {
            runtime: Runtime::BareMetal,
            ..f.policy.clone()
        },
        Policy {
            current_sequence: 6,
            ..f.policy.clone()
        },
        Policy {
            inactive_slot: 0,
            ..f.policy.clone()
        },
        Policy {
            layout: 2,
            ..f.policy.clone()
        },
        Policy {
            image_length: 200..=5000,
            ..f.policy.clone()
        },
    ] {
        assert_eq!(
            f.with(
                Trust {
                    policy: &p,
                    ..f.auth()
                },
                Request::Install(1)
            ),
            Err(Error::Identity)
        );
    }
    let mut map = MAP;
    map.boot_log.swap(0, 1);
    let mut storage = Storage::new(&f.nor);
    let mut boot = Boot::open(&mut storage, &map, f.auth(), Request::PowerOn, LIMITS, 0).unwrap();
    let result = (0..100).find_map(|i| match boot.poll(i, true) {
        Poll::Ready(r) => Some(r),
        Poll::Pending => None,
    });
    assert_eq!(result, Some(Err(Error::Identity)));
    assert_eq!(f.nor.count(), 0);
}

#[test]
fn stack_mandatory_vectors_and_thumb_entry_are_rechecked_even_for_signed_images() {
    for (offset, value) in [
        (0, RAM - 8),
        (4, APP + 196),
        (4, B + 197),
        (4, APP + 8193),
        (8, 0),
        (12, 0),
        (192, A + 1),
    ] {
        let mut old = payload(4100, 1);
        old[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let f = Fixture::images(old, payload(4200, 2));
        assert_eq!(f.run(Request::Provision), Err(Error::Vectors));
        assert_eq!(f.nor.count(), 0);
    }
    // Both are legal stage 3 vectors. Boot imposes an exact MSP and NMI.
    for (offset, value) in [(0, RAM - 8), (8, 0)] {
        let mut new = payload(4200, 2);
        new[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let f = Fixture::images(payload(4100, 1), new);
        f.provision();
        f.receive();
        let n = f.nor.count();
        assert_eq!(f.run(Request::Install(1)), Err(Error::Vectors));
        assert_eq!(f.nor.count(), n);
    }
}

#[test]
fn only_changed_sectors_are_rebuilt_and_both_length_directions_clean_tails() {
    let old = payload(8500, 0x9a);
    for n in [198, 4096, 4097, 8192, 8500, 11_111, 12_288] {
        let f = Fixture::images(old.clone(), payload(n, 0x9a));
        f.provision();
        f.receive();
        let before = f.nor.snapshot();
        f.nor.restore(before.clone());
        f.install(1);
        let erases: Vec<_> = f
            .nor
            .0
            .borrow()
            .ops
            .iter()
            .copied()
            .filter(|&(a, size)| a < A && size == 4096)
            .collect();
        f.check(&f.new, &before);
        let desired = f.nor.snapshot();
        let changed: Vec<_> = (APP..A)
            .step_by(4096)
            .filter_map(|a| {
                let off = a as usize;
                (before[off..off + 4096] != desired[off..off + 4096]).then_some((a, 4096))
            })
            .collect();
        assert_eq!(erases, changed);
        assert!(
            matches!(f.run(Request::PowerOn),Ok(Outcome::Ready{confirmed,..}) if confirmed==f.old_id)
        );
        f.check(&f.old, &before);
    }
}

#[test]
fn damaged_active_is_repaired_from_confirmed_source_or_isolated() {
    let f = staged();
    let base = f.nor.snapshot();
    f.nor.flip(APP + 300);
    assert!(
        matches!(f.run(Request::PowerOn),Ok(Outcome::Ready{confirmed,..}) if confirmed==f.old_id)
    );
    f.check(&f.old, &base);
    f.nor.restore(base.clone());
    f.nor.flip(APP + 1);
    f.nor.flip(A + 300);
    assert_eq!(f.run(Request::PowerOn), Err(Error::Verify));
    assert_eq!(f.nor.count(), 0);
    f.nor.restore(base);
    let (t, _) = f.install(1);
    let n = f.nor.count();
    f.nor.flip(APP + 500);
    assert_eq!(f.run(Request::Confirm(t)), Err(Error::Verify));
    f.nor.flip(A + 300);
    assert_eq!(f.run(Request::PowerOn), Err(Error::Verify));
    assert_eq!(f.nor.count(), n);
}

#[test]
fn wrapped_clock_deadline_frozen_clock_and_revocation_precedence() {
    let f = staged();
    let start = u32::MAX - 2;
    for (elapsed, authorized, reason) in [
        (4_u32, true, Error::Timeout),
        (5, true, Error::Timeout),
        (4, false, Error::Revoked),
    ] {
        let mut s = Storage::new(&f.nor);
        let mut b = Boot::open(
            &mut s,
            &MAP,
            f.auth(),
            Request::PowerOn,
            Limits { ticks: 4, polls: 5 },
            start,
        )
        .unwrap();
        assert_eq!(b.poll(start.wrapping_add(3), true), Poll::Pending);
        let calls = f.nor.calls();
        assert_eq!(
            b.poll(start.wrapping_add(elapsed), authorized),
            Poll::Ready(Err(reason))
        );
        assert_eq!(calls, f.nor.calls());
    }
    let mut s = Storage::new(&f.nor);
    let mut b = Boot::open(
        &mut s,
        &MAP,
        f.auth(),
        Request::PowerOn,
        Limits {
            ticks: 16,
            polls: 2,
        },
        start,
    )
    .unwrap();
    assert_eq!(b.poll(start, true), Poll::Pending);
    assert_eq!(b.poll(start, true), Poll::Pending);
    let calls = f.nor.calls();
    assert_eq!(b.poll(start, true), Poll::Ready(Err(Error::Timeout)));
    assert_eq!(calls, f.nor.calls());
    assert_eq!(f.nor.count(), 0);
}

#[test]
fn one_call_per_step_revocation_deadlines_and_ambiguous_outcomes() {
    let f = staged();
    let saved = f.nor.snapshot();
    for (injection, err, suspect) in [
        (FaultAt::Block, Error::Timeout, false),
        (FaultAt::DenyLog, Error::Revoked, false),
        (FaultAt::DenyApp, Error::Revoked, false),
        (FaultAt::FailedRead, Error::Media, false),
        (FaultAt::Refused, Error::Media, false),
        (FaultAt::Lost, Error::Uncertain, true),
        (FaultAt::UnknownRead, Error::Uncertain, true),
        (FaultAt::WrongTicket, Error::Stale, true),
        (FaultAt::BadReadback, Error::Verify, true),
        (FaultAt::Busy, Error::Timeout, true),
    ] {
        f.nor.restore(saved.clone());
        f.nor.fault(injection);
        let mut s = Storage::new(&f.nor);
        assert_eq!(f.drive(&mut s, f.auth(), Request::Install(1)), Err(err));
        assert_eq!(s.suspect().is_some(), suspect);
        assert!(f.nor.count() <= usize::from(suspect));
        if suspect {
            assert_eq!(s.suspect().unwrap().cause, err);
            let calls = f.nor.calls();
            assert_eq!(
                f.drive(&mut s, f.auth(), Request::PowerOn),
                Err(Error::Uncertain)
            );
            assert_eq!(calls, f.nor.calls());
        }
    }
    for kind in 0..4 {
        f.nor.restore(saved.clone());
        let mut s = Storage::new(&f.nor);
        {
            let mut b = Boot::open(&mut s, &MAP, f.auth(), Request::Install(1), LIMITS, 0).unwrap();
            for _ in 0..LIMITS.polls {
                assert_eq!(b.poll(1, true), Poll::Pending);
                if f.nor.count() > 0 {
                    break;
                }
            }
            assert_eq!(f.nor.count(), 1);
            match kind {
                0 => assert_eq!(b.poll(2, false), Poll::Ready(Err(Error::Revoked))),
                1 => assert_eq!(b.poll(LIMITS.ticks, true), Poll::Ready(Err(Error::Timeout))),
                2 => {
                    f.nor.fault(FaultAt::DenyApp);
                    assert_eq!(b.poll(2, true), Poll::Ready(Err(Error::Revoked)));
                }
                _ => {} // Drop while issued.
            }
        }
        assert!(s.suspect().is_some());
        assert_eq!(
            f.drive(&mut s, f.auth(), Request::PowerOn),
            Err(Error::Uncertain)
        );
        assert_eq!(f.nor.count(), 1);
    }
}
