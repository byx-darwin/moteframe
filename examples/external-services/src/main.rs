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
mod shared {
    use moteframe_services::resources::{Completion, Lease, Map};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Actor {
        Owner,
        A,
        B,
    }

    struct Session<'a> {
        generation: u32,
        lease: Option<Lease<'a>>,
        subscribers: [bool; 2],
    }

    impl<'a> Session<'a> {
        fn open(routes: &'a Map, generation: u32) -> Self {
            Self {
                generation,
                lease: Some(routes.claim(0, 1).unwrap()),
                subscribers: [true; 2],
            }
        }

        // The caller comes from the dispatcher, independently of the requested subscriber.
        fn unsubscribe(&mut self, generation: u32, caller: Actor, subscriber: Actor) -> bool {
            if caller != subscriber || generation != self.generation {
                return false;
            }
            let index = match subscriber {
                Actor::A => 0,
                Actor::B => 1,
                Actor::Owner => return false,
            };
            std::mem::take(&mut self.subscribers[index])
        }

        fn release(&mut self, generation: u32, caller: Actor, completion: Completion) -> bool {
            if caller != Actor::Owner
                || generation != self.generation
                || self.subscribers.contains(&true)
            {
                return false;
            }
            let Some(lease) = self.lease.take() else {
                return false;
            };
            if let Err(pending) = lease.release(completion) {
                assert!(!pending.writable(1));
                self.lease = Some(pending);
                return false;
            }
            true
        }

        fn deliver(&self, generation: u32, subscriber: Actor) -> bool {
            let active = match subscriber {
                Actor::A => self.subscribers[0],
                Actor::B => self.subscribers[1],
                Actor::Owner => false,
            };
            generation == self.generation
                && active
                && self.lease.as_ref().is_some_and(|lease| lease.readable(1))
        }
    }

    pub(super) fn exercise() {
        use Actor::{A, B, Owner};
        let routes = Map::new(0, 1);
        for generation in [1, 2] {
            let mut session = Session::open(&routes, generation);
            if generation == 2 {
                assert!(!session.unsubscribe(1, A, A));
                assert!(!session.deliver(1, A));
            }
            assert!(!session.unsubscribe(generation, A, B));
            assert!(session.deliver(generation, A));
            assert!(session.deliver(generation, B));
            assert!(session.unsubscribe(generation, A, A));
            assert!(!session.unsubscribe(generation, A, A));
            assert!(!session.deliver(generation, A));
            assert!(!session.release(generation, Owner, Completion::Idle));
            assert!(session.deliver(generation, B));
            assert!(session.unsubscribe(generation, B, B));
            // No subscribers remain. Only identity and generation can prevent release.
            assert!(!session.release(generation, B, Completion::Idle));
            if generation == 2 {
                assert!(!session.release(1, Owner, Completion::Idle));
            }
            assert_eq!(routes.held(), 1);
            assert!(!session.release(generation, Owner, Completion::Uncertain));
            assert_eq!(routes.held(), 1);
            assert_eq!(
                routes.claim(0, 1).unwrap_err(),
                moteframe_services::resources::Error::Busy
            );
            assert!(session.release(generation, Owner, Completion::Idle));
            assert!(!session.release(generation, Owner, Completion::Idle));
            assert!(!session.deliver(generation, B));
            assert_eq!(routes.held(), 0);
        }
        println!("full: rollback and shared ownership verified");
    }
}

fn main() {
    #[cfg(feature = "full")]
    {
        exercise(None);
        exercise(Some(2));
        exercise(Some(4));
        failed_cleanup();
        shared::exercise();
    }
    #[cfg(not(feature = "full"))]
    println!("minimal: no services");
}
