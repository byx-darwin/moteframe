//! Fresh, quiescent cold snapshots are a separate oracle. The original
//! suspect owner must stay fenced, even when the last byte reached NOR.
use super::*;

fn interrupted(
    f: &Fixture,
    before: &[u8],
    request: Request,
    after: usize,
    prefix: usize,
) -> Vec<u8> {
    f.nor.restore(before.to_vec());
    f.nor.fault(FaultAt::Cut { after, prefix });
    let mut owner = Storage::new(&f.nor);
    assert_eq!(
        f.drive(&mut owner, f.auth(), request),
        Err(Error::Uncertain)
    );
    assert_eq!(f.nor.count(), after + 1);
    assert_eq!(owner.suspect().unwrap().cause, Error::Uncertain);
    let calls = f.nor.calls();
    assert_eq!(
        f.drive(&mut owner, f.auth(), Request::PowerOn),
        Err(Error::Uncertain)
    );
    assert_eq!(f.nor.calls(), calls);
    f.nor.snapshot()
}

fn cuts(f: &Fixture, before: &[u8], request: Request) {
    f.nor.restore(before.to_vec());
    f.run(request).unwrap();
    let ops = f.nor.0.borrow().ops.clone();
    assert!(ops.len() >= 3);
    for (i, &(at, len)) in ops.iter().enumerate() {
        // Includes complete-before-ACK and every distinct durable snapshot
        // between commands. Read-only poll steps share those same bytes.
        for prefix in [0, 1, len / 2, len - 1, len] {
            let cold = interrupted(f, before, request, i, prefix);
            f.nor.restore(cold);
            let committed =
                matches!(request, Request::Confirm(_)) && i + 1 == ops.len() && prefix == len;
            let event = f
                .run(Request::PowerOn)
                .unwrap_or_else(|e| panic!("{request:?} {at}/{prefix}: {e:?}"));
            if committed {
                assert!(matches!(event,Outcome::Advance{confirmed,..} if confirmed==f.new_id));
                f.check(&f.new, before);
            } else {
                assert!(matches!(event,Outcome::Ready{confirmed,..} if confirmed==f.old_id));
                f.check(&f.old, before);
            }
            let count = f.nor.count();
            assert_eq!(f.run(Request::PowerOn).unwrap(), event);
            assert_eq!(count, f.nor.count());
        }
    }
}

#[test]
fn cut_each_install_confirmation_and_rollback_command_including_lost_ack() {
    let f = Fixture::new();
    let first = f.provision();
    f.receive();
    let stable = f.nor.snapshot();
    let (trial, _) = f.install(first);
    let attempted = f.nor.snapshot();
    cuts(&f, &stable, Request::Install(first));
    cuts(&f, &attempted, Request::Confirm(trial));
    cuts(&f, &attempted, Request::PowerOn);
}

#[test]
fn resume_rechecks_both_copies_and_skips_already_identical_sector() {
    let f = Fixture::new();
    let first = f.provision();
    f.receive();
    let stable = f.nor.snapshot();
    f.nor.restore(stable.clone());
    f.install(first);
    let ops = f.nor.0.borrow().ops.clone();
    let second = ops
        .iter()
        .position(|&(at, n)| at == APP + S && n == 4096)
        .unwrap();
    let cold = interrupted(&f, &stable, Request::Install(first), second, 2317);
    for bad in [A + 220, B + 220] {
        f.nor.restore(cold.clone());
        f.nor.flip(bad);
        assert_eq!(f.run(Request::Install(first)), Err(Error::Verify));
        assert_eq!(f.nor.count(), 0);
        if bad >= B {
            // A withdrawn release cannot resume, yet trusted recovery remains possible.
            let auth = Trust {
                approved: None,
                ..f.auth()
            };
            assert!(
                matches!(f.with(auth,Request::PowerOn),Ok(Outcome::Ready{confirmed,..}) if confirmed==f.old_id)
            );
        }
    }
    f.nor.restore(cold);
    assert_eq!(f.run(Request::Install(first + 1)), Err(Error::Stale));
    assert_eq!(f.nor.count(), 0);
    f.install(first);
    assert!(f.nor.0.borrow().ops.iter().all(|&(a, _)| a >= APP + S));
    f.check(&f.new, &stable);
}

#[test]
fn missing_launch_marker_never_grants_a_second_trial_or_late_confirmation() {
    let f = Fixture::new();
    let first = f.provision();
    f.receive();
    let stable = f.nor.snapshot();
    let (t, _) = f.install(first);
    assert_eq!(t.generation(), 4);
    f.nor.flip(LOG + S + 260);
    let count = f.nor.count();
    assert_eq!(f.run(Request::Confirm(t)), Err(Error::Stale));
    assert_eq!(f.run(Request::Install(first)), Err(Error::Stale));
    assert_eq!(f.nor.count(), count);
    let Outcome::Ready { generation, .. } = f.run(Request::PowerOn).unwrap() else {
        panic!()
    };
    f.check(&f.old, &stable);
    let (second, _) = f.install(generation);
    assert_ne!(second, t);
    assert_eq!(f.run(Request::Confirm(t)), Err(Error::Stale));
    assert!(matches!(
        f.run(Request::Confirm(second)),
        Ok(Outcome::Advance { .. })
    ));
}

#[test]
fn initial_provisioning_never_reformats_an_incomplete_or_missing_journal() {
    let f = Fixture::new();
    let blank = f.nor.snapshot();
    assert_eq!(f.run(Request::PowerOn), Err(Error::Dirty));
    let image = interrupted(&f, &blank, Request::Provision, 0, 65);
    f.nor.restore(image);
    assert_eq!(f.run(Request::Provision), Err(Error::Dirty));
    assert_eq!(f.run(Request::PowerOn), Err(Error::Dirty));
    assert_eq!(f.nor.count(), 0);
}
