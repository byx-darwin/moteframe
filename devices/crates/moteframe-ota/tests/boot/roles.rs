use super::*;

#[test]
fn a_b_a_swaps_logical_copies_without_lowering_the_floor_or_replaying_health() {
    let mut f = Fixture::new();
    f.provision();
    f.receive();
    let (receipt, _) = f.install(1);
    let Outcome::Advance {
        confirmed,
        generation,
    } = f.run(Request::Confirm(receipt)).unwrap()
    else {
        panic!()
    };
    assert_eq!(confirmed, f.new_id);
    assert_eq!(generation, 5);
    // External monotonic store switches and only now retires old MFR3.
    f.policy.current_sequence = confirmed.sequence();
    f.policy.inactive_slot = 0;
    f.old_id = confirmed;
    f.old = f.new;
    f.new = payload(5967, 0xc7);
    let (candidate, proof) = sign(&f.key, &f.policy, 0, 9, &f.new);
    f.new_id = candidate;
    {
        let mut model = f.nor.0.borrow_mut();
        model.bytes[13 * S as usize..LOG as usize].fill(0xff);
        model.bytes[MAP.proofs[0] as usize..][..136].copy_from_slice(&proof.encode());
    }
    let count = f.nor.count();
    assert_eq!(f.run(Request::Confirm(receipt)), Err(Error::Identity));
    assert_eq!(count, f.nor.count());
    assert!(
        matches!(f.run(Request::PowerOn),Ok(Outcome::Ready{confirmed,..}) if confirmed==f.old_id)
    );
    f.receive();
    let prepared = f.nor.snapshot();
    let (second, entry) = f.install(generation);
    assert_eq!(entry.vtor, APP);
    assert_eq!(second.candidate().slot(), 0);
    assert_eq!(f.run(Request::Confirm(receipt)), Err(Error::Stale));
    f.check(&f.new, &prepared);
    let Outcome::Ready {
        generation,
        confirmed,
        ..
    } = f.run(Request::PowerOn).unwrap()
    else {
        panic!()
    };
    assert_eq!(confirmed, f.old_id);
    f.check(&f.old, &prepared);
    let (again, _) = f.install(generation);
    assert_eq!(f.run(Request::Confirm(second)), Err(Error::Stale));
    let Outcome::Advance { confirmed, .. } = f.run(Request::Confirm(again)).unwrap() else {
        panic!()
    };
    assert_eq!(confirmed, candidate);
    f.check(&f.new, &prepared);
}

fn generation(f: &Fixture, at: u32, g: u32) {
    let mut m = f.nor.0.borrow_mut();
    let body = &mut m.bytes[at as usize..];
    body[4..8].copy_from_slice(&g.to_le_bytes());
    let checksum = (!moteframe_ota::crc_update(u32::MAX, &body[..124])).to_le_bytes();
    body[124..128].copy_from_slice(&checksum);
    body[256..260].copy_from_slice(&checksum);
}

#[test]
fn checksum_valid_conflicts_exhaustion_and_changed_predecessor_are_refused() {
    let f = Fixture::new();
    f.provision();
    f.receive();
    let initial = f.nor.snapshot();
    f.install(1);
    generation(&f, LOG + S, 18);
    let count = f.nor.count();
    assert_eq!(f.run(Request::PowerOn), Err(Error::Conflict));
    assert_eq!(count, f.nor.count());
    f.nor.restore(initial.clone());
    generation(&f, LOG, u32::MAX);
    assert_eq!(f.run(Request::Install(u32::MAX)), Err(Error::Conflict));
    assert_eq!(f.nor.count(), 0);
    f.nor.restore(initial);
    let mut store = Storage::new(&f.nor);
    let mut loader =
        Boot::open(&mut store, &MAP, f.auth(), Request::Install(1), LIMITS, 0).unwrap();
    for n in 0..33 {
        assert_eq!(loader.poll(n, true), Poll::Pending);
    }
    generation(&f, LOG, 3);
    let result = (33..=LIMITS.polls).find_map(|n| match loader.poll(n, true) {
        Poll::Pending => None,
        Poll::Ready(r) => Some(r),
    });
    assert_eq!(result, Some(Err(Error::Stale)));
    assert_eq!(f.nor.count(), 0);
}

#[test]
fn no_proof_retirement_until_new_anchor_and_no_implicit_floor_change() {
    let f = Fixture::new();
    f.provision();
    f.receive();
    let (trial, _) = f.install(1);
    let withdrawn = Trust {
        approved: None,
        ..f.auth()
    };
    assert_eq!(
        f.with(withdrawn, Request::Confirm(trial)),
        Err(Error::Identity)
    );
    let promoted = f.run(Request::Confirm(trial)).unwrap();
    let count = f.nor.count();
    assert_eq!(f.with(withdrawn, Request::PowerOn), Err(Error::Identity));
    assert_eq!(f.run(Request::PowerOn), Ok(promoted));
    f.nor.flip(MAP.proofs[1] + 80);
    assert_eq!(f.run(Request::PowerOn), Err(Error::Identity));
    assert_eq!(f.nor.count(), count);
}

// The only surviving sector may be in either slot. Keep its parity and both
// CRC fields valid so these cases exercise the state machine, not its parser.
fn single_record(f: &Fixture, state: &[u8], g: u32) {
    let mut snapshot = state.to_vec();
    let offset = if g.is_multiple_of(2) { S } else { 0 };
    let at = LOG + offset;
    let peer = LOG + S - offset;
    snapshot.copy_within(LOG as usize..(LOG + S) as usize, at as usize);
    snapshot[peer as usize..][..S as usize].fill(0xff);
    f.nor.restore(snapshot);
    generation(f, at, g);
}

#[test]
fn generation_budget_precedes_the_first_repair_mutation() {
    let f = Fixture::new();
    f.provision();
    let stable = f.nor.snapshot();
    for g in [u32::MAX - 1, u32::MAX] {
        single_record(&f, &stable, g);
        assert!(
            matches!(f.run(Request::PowerOn), Ok(Outcome::Ready {generation, ..}) if generation==g)
        );
        f.nor.flip(APP + 300);
        let damaged = f.nor.snapshot();
        assert_eq!(f.run(Request::PowerOn), Err(Error::Conflict));
        assert_eq!(f.nor.count(), 0);
        assert_eq!(damaged, f.nor.snapshot());
    }
    single_record(&f, &stable, u32::MAX - 2);
    f.nor.flip(APP + 300);
    let repaired = f.run(Request::PowerOn).unwrap();
    assert!(matches!(
        repaired,
        Outcome::Ready {
            generation: u32::MAX,
            ..
        }
    ));
    f.check(&f.old, &stable);
    let count = f.nor.count();
    assert_eq!(f.run(Request::PowerOn), Ok(repaired));
    assert_eq!(f.nor.count(), count);
}

#[test]
fn a_single_promotion_must_have_a_reachable_generation() {
    let f = Fixture::new();
    f.provision();
    f.receive();
    let (trial, _) = f.install(1);
    let ack = f.run(Request::Confirm(trial)).unwrap();
    let confirmed = f.nor.snapshot();
    for g in [3, 4, 6] {
        single_record(&f, &confirmed, g);
        assert_eq!(f.run(Request::PowerOn), Err(Error::Conflict));
        assert_eq!(f.nor.count(), 0);
    }
    single_record(&f, &confirmed, 5);
    assert_eq!(f.run(Request::PowerOn), Ok(ack));
    assert_eq!(f.nor.count(), 0);
}

#[test]
fn logs_do_not_disclose_identity_receipts_or_key_bytes() {
    let f = Fixture::new();
    f.provision();
    f.receive();
    let (t, _) = f.install(1);
    let digest = format!("{:?}", t.candidate().digest());
    let debug = format!(
        "{:?} {:?} {:?} {:?}",
        f.auth(),
        t,
        t.candidate(),
        Request::Confirm(t)
    );
    assert!(!debug.contains(&digest));
    assert!(!debug.contains("VerifyingKey"));
    assert!(!debug.contains("slot"));
}
