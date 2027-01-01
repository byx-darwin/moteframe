use super::*;

#[test]
fn reject_overlaps_aliases_short_copies_bad_vectors_and_wrapping_maps() {
    let l = MAP.receiver(1).unwrap();
    assert_eq!(l.active, APP..A);
    assert_eq!(l.candidate, B..13 * S);
    assert_eq!(l.journals, MAP.receive_log);
    assert_eq!(l.boot_end, MAP.loader.end);
    assert_eq!(MAP.receiver(2), Err(Error::Layout));
    for m in [
        Map {
            loader: 0..S,
            ..MAP
        },
        Map {
            boot_log: [LOG, 13 * S],
            ..MAP
        },
        Map {
            boot_log: [LOG, LOG],
            ..MAP
        },
        Map {
            proofs: [18 * S, 17 * S],
            ..MAP
        },
        Map {
            proofs: [18 * S, u32::MAX - S + 1],
            ..MAP
        },
        Map {
            active: S..APP,
            ..MAP
        },
        Map {
            copies: [A..B, B..12 * S],
            ..MAP
        },
        Map {
            copies: [A..B, A..B],
            ..MAP
        },
        Map { ram: 0..RAM, ..MAP },
        Map {
            initial_msp: RAM - 1,
            ..MAP
        },
        Map {
            required: 1 << 49,
            ..MAP
        },
        Map { required: 0, ..MAP },
        Map {
            vector_bytes: 260,
            ..MAP
        },
    ] {
        assert_eq!(m.receiver(0), Err(Error::Layout));
    }
}

#[test]
fn independent_health_confirmation_and_unconfirmed_reset() {
    let f = Fixture::new();
    let first = f.provision();
    assert_eq!(first, 1);
    f.receive();
    let before = f.nor.snapshot();
    let (trial, entry) = f.install(first);
    assert_eq!(entry.vtor, APP);
    assert_eq!(entry.msp, RAM);
    assert_eq!(entry.reset, APP + 197);
    f.check(&f.new, &before);
    let attempted = f.nor.snapshot();
    let ready = f.run(Request::PowerOn).unwrap();
    assert!(matches!(ready, Outcome::Ready {confirmed, ..} if confirmed==f.old_id));
    f.check(&f.old, &before);
    assert_eq!(f.run(Request::Confirm(trial)), Err(Error::Stale));
    assert_eq!(f.run(Request::Install(first)), Err(Error::Stale));
    f.nor.restore(attempted);
    let next = f.run(Request::Confirm(trial)).unwrap();
    assert!(matches!(next,Outcome::Advance {confirmed,..} if confirmed==f.new_id));
    let count = f.nor.count();
    assert_eq!(f.run(Request::Confirm(trial)).unwrap(), next);
    assert_eq!(f.run(Request::PowerOn).unwrap(), next);
    assert_eq!(f.nor.count(), count);
    let mut policy = f.policy.clone();
    policy.current_sequence = 8;
    policy.inactive_slot = 0;
    let auth = Trust {
        prerequisites: PRE,
        confirmed: f.new_id,
        approved: None,
        policy: &policy,
        key: f.key.verifying_key(),
    };
    assert!(
        matches!(f.with(auth,Request::PowerOn),Ok(Outcome::Ready {confirmed,..}) if confirmed==f.new_id)
    );
    assert_eq!(f.nor.count(), count);
    f.check(&f.new, &before);
}

#[test]
fn a_copy_is_not_a_release_and_publication_does_not_install() {
    let f = Fixture::new();
    let first = f.provision();
    let count = f.nor.count();
    assert_eq!(f.run(Request::Install(first)), Err(Error::Identity));
    f.receive();
    let auth = Trust {
        approved: None,
        ..f.auth()
    };
    let published = f.nor.count();
    assert!(published > count);
    assert_eq!(f.with(auth, Request::Install(first)), Err(Error::Identity));
    assert!(
        matches!(f.run(Request::PowerOn),Ok(Outcome::Ready {confirmed,..}) if confirmed==f.old_id)
    );
    assert_eq!(f.nor.count(), published);
}
