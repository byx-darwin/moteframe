//! No hardware required. All resources and event IDs are synthetic.
#[cfg(feature = "resources")]
#[test]
fn permission_conflict_and_uncertain_release() {
    use moteframe_services::resources::{Completion, Error, Map};
    let board = Map::new(1, 6);
    assert_eq!(board.claim(0, 0).err(), Some(Error::Invalid));
    assert_eq!(board.claim(1, 1).err(), Some(Error::Invalid));
    assert_eq!(board.claim(0, 1).err(), Some(Error::Denied));
    assert_eq!(board.claim(8, 0).err(), Some(Error::Denied));
    assert_eq!(Map::new(1, 1).claim(0, 1).err(), Some(Error::Denied));
    let Ok(lease) = board.claim(1, 2) else {
        panic!()
    };
    assert!(lease.readable(3));
    assert!(!lease.writable(3));
    assert!(lease.writable(2));
    assert!(!lease.writable(0));
    assert_eq!(board.claim(0, 6).err(), Some(Error::Busy));
    assert_eq!(board.held(), 3);
    let Err(lease) = lease.release(Completion::Uncertain) else {
        panic!()
    };
    assert!(!lease.readable(1));
    assert!(!lease.writable(2));
    assert_eq!(board.claim(1, 0).err(), Some(Error::Busy));
    assert!(lease.release(Completion::Idle).is_ok());
    assert_eq!(board.held(), 0);
    assert!(board.claim(0, 4).is_ok());
    assert_eq!(board.held(), 4);
    assert_eq!(board.claim(0, 4).err(), Some(Error::Busy));
}

#[cfg(feature = "logging")]
#[test]
fn bounded_and_filtered() {
    use moteframe_services::logging::{Level, Log, Outcome};
    let log = Log::<2>::new(Level::Info, 1 << 3);
    assert_eq!(log.emit(Level::Debug, 3, 0), Outcome::Filtered);
    assert_eq!(log.emit(Level::Error, 2, 1), Outcome::Filtered);
    assert_eq!(log.emit(Level::Error, 32, 1), Outcome::Filtered);
    assert_eq!(log.emit(Level::Info, 3, 2), Outcome::Written);
    assert_eq!(log.emit(Level::Warn, 3, 3), Outcome::Written);
    assert_eq!(log.emit(Level::Error, 3, 4), Outcome::Overwrote);
    assert_eq!(log.recent(0), Some((Level::Error, 3, 4)));
    assert_eq!(log.recent(1), Some((Level::Warn, 3, 3)));
    assert_eq!(log.recent(2), None);
    assert_eq!(
        Log::<0>::new(Level::Debug, !0).emit(Level::Info, 0, 1),
        Outcome::Disabled
    );
    assert!(!format!("{log:?}").contains("Warn"));
}

#[cfg(feature = "diagnostics")]
#[test]
fn first_failure_survives_cleanup_and_progress() {
    use moteframe_services::Monitor;
    let monitor = Monitor::new();
    monitor.start();
    monitor.ready();
    monitor.fail(0x8000_0001);
    monitor.fail(42);
    monitor.ready();
    let report = monitor.snapshot();
    assert_eq!(report.first, 0x8000_0001);
    assert_eq!(report.last, 42);
    assert_eq!(report.faults, 2);
    assert!(report.failed());
    assert!(!format!("{report:?}").contains("42"));
}

#[cfg(feature = "logging")]
#[test]
fn overwritten_events_and_long_faults_are_observable() {
    use moteframe_services::{Monitor, logging::Level};
    let m = Monitor::new();
    assert_eq!(m.recent(0), None);
    m.start();
    m.ready();
    m.fail(3);
    m.fail(4);
    m.fail(0x1_0001);
    assert_eq!(m.recent(0), Some((Level::Error, 0, 0xffff)));
    assert_eq!(m.recent(3), Some((Level::Info, 0, 2)));
    assert_eq!(m.lost(), 1);
}

#[cfg(feature = "resources")]
#[test]
fn overlapping_clients_get_only_one_grant() {
    use moteframe_services::resources::Map;
    use std::{sync::Barrier, thread};
    let map = Map::new(0, 7);
    let barrier = Barrier::new(2);
    thread::scope(|s| {
        let first = s.spawn(|| {
            barrier.wait();
            map.claim(0, 3).is_ok()
        });
        barrier.wait();
        let second = map.claim(0, 6).is_ok();
        assert!(matches!(first.join(),Ok(granted) if granted!=second));
    });
    assert!(matches!(map.held(), 3 | 6));
}
