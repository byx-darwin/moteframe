//! Synthetic host consumer. No board access.
#![forbid(unsafe_code)]

#[cfg(feature = "full")]
fn exercise(failure: Option<u32>) {
    use moteframe_services::{
        Monitor,
        resources::{Completion, Map},
    };

    let routes = Map::new(0, 7);
    let monitor = Monitor::new();
    monitor.start();
    let mut started = Vec::new();
    let mut events = Vec::new();
    for bit in [1, 2, 4] {
        let Ok(lease) = routes.claim(0, bit) else {
            panic!("expected a free route")
        };
        events.push(bit);
        if failure == Some(bit) {
            monitor.fail(bit);
            lease.release(Completion::Idle).unwrap();
            events.push(100 + bit);
            break;
        }
        started.push((bit, lease));
    }
    if failure.is_none() {
        monitor.ready();
    }
    for (bit, lease) in started.into_iter().rev() {
        lease.release(Completion::Idle).unwrap();
        events.push(10 + bit);
    }
    assert_eq!(routes.held(), 0);
    assert_eq!(monitor.snapshot().first, failure.unwrap_or_default());
    assert!(monitor.recent(0).is_some());
    match failure {
        None => assert_eq!(events, [1, 2, 4, 14, 12, 11]),
        Some(2) => assert_eq!(events, [1, 2, 102, 11]),
        Some(4) => assert_eq!(events, [1, 2, 4, 104, 12, 11]),
        _ => panic!("unexpected fault injection"),
    }
}

#[cfg(feature = "full")]
fn failed_cleanup() {
    use moteframe_services::{
        Monitor,
        resources::{Completion, Error, Map},
    };

    let routes = Map::new(0, 7);
    let monitor = Monitor::new();
    monitor.start();
    let mut started = vec![
        (1, routes.claim(0, 1).unwrap()),
        (2, routes.claim(0, 2).unwrap()),
    ];
    let partial = routes.claim(0, 4).unwrap();
    monitor.fail(4);
    partial.release(Completion::Idle).unwrap();
    let mut pending = None;
    let mut stopped = Vec::new();
    // An independent route can stop while the other is quarantined.
    for _ in 0..2 {
        while let Some((bit, lease)) = started.pop() {
            stopped.push(bit);
            if bit == 2 {
                pending = Some(lease.release(Completion::Uncertain).unwrap_err());
                monitor.fail(102);
            } else {
                lease.release(Completion::Idle).unwrap();
            }
        }
    }
    assert_eq!(stopped, [2, 1]);
    assert_eq!(
        (monitor.snapshot().first, monitor.snapshot().last),
        (4, 102)
    );
    assert_eq!(routes.held(), 2);
    let blocked = routes.claim(0, 2).unwrap_err();
    assert_eq!(blocked, Error::Busy);
    let pending = pending.unwrap();
    assert!(!pending.writable(2));
    pending.release(Completion::Idle).unwrap();
    let next = routes.claim(0, 2).unwrap();
    next.release(Completion::Idle).unwrap();
    assert_eq!(routes.held(), 0);
}

#[cfg(feature = "full")]
fn shared_route() {
    use moteframe_services::resources::{Completion, Map};
    let routes = Map::new(0, 1);
    let mut owner = Some(routes.claim(0, 1).unwrap());
    let mut subscribers = 3u8;
    let mut delivered = Vec::new();
    let mut releases = 0;
    for (unsubscribe, callback) in [(1, 1), (1, 2), (2, 2), (2, 1)] {
        subscribers &= !unsubscribe;
        if subscribers == 0
            && let Some(lease) = owner.take()
        {
            lease.release(Completion::Idle).unwrap();
            releases += 1;
        }
        if subscribers & callback != 0 {
            assert!(owner.as_ref().unwrap().readable(1));
            delivered.push(callback);
        }
        assert_eq!(routes.held(), u32::from(subscribers != 0));
    }
    assert_eq!(delivered, [2]);
    assert_eq!(releases, 1);
}

fn main() {
    #[cfg(feature = "full")]
    {
        exercise(None);
        exercise(Some(2));
        exercise(Some(4));
        failed_cleanup();
        shared_route();
        println!("full: rollback verified");
    }
    #[cfg(not(feature = "full"))]
    println!("minimal: no services");
}
