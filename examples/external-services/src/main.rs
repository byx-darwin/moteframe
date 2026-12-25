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
            assert!(lease.release(Completion::Idle).is_ok());
            events.push(100 + bit);
            break;
        }
        started.push((bit, lease));
    }
    if failure.is_none() {
        monitor.ready();
    }
    for (bit, lease) in started.into_iter().rev() {
        assert!(lease.release(Completion::Idle).is_ok());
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

fn main() {
    #[cfg(feature = "full")]
    {
        exercise(None);
        exercise(Some(2));
        exercise(Some(4));
        println!("full: rollback verified");
    }
    #[cfg(not(feature = "full"))]
    println!("minimal: no services");
}
