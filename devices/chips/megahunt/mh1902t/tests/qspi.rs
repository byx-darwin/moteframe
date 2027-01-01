//! Independent QSPI controller observations, bus faults and region checks.
#![cfg(feature = "qspi-read")]

use mh1902t_chip::peripherals::qspi::{
    BASE, Bus, Command, Error, Fault, Geometry, Identification, Model, Probe, Profile, ReadPort,
    Reply, Wait,
};
use std::cell::RefCell;

const ID: [u8; 3] = [0xef, 0x40, 0x13];
const STATUS: [u8; 2] = [0x04, 0x02];
const SIZE: u32 = 512 * 1024;
const APP: u32 = BASE + 65536;
const END: u32 = APP + 131_072;
const PROFILE: Profile<'static> = Profile {
    jedec: ID,
    geometry: Geometry {
        capacity: SIZE,
        page: 256,
        sector: 4096,
    },
    status: STATUS,
    protected: &[BASE + 4096..APP, END..BASE + SIZE],
};

fn ok<T>(value: Result<T, Error>) -> T {
    match value {
        Ok(t) => t,
        Err(e) => panic!("{e:?}"),
    }
}

fn finish<'a>(probe: &mut Probe<'a, impl ReadPort>, now: u32) -> Result<Identification<'a>, Error> {
    for tick in 0..80 {
        if let Some(id) = probe.step(now.wrapping_add(tick))? {
            return Ok(id);
        }
    }
    panic!("exceeded test budget")
}

fn identify(profile: Profile<'_>) -> Identification<'_> {
    let mut probe = ok(Probe::new(
        Model::new(profile.jedec, profile.status, 0),
        profile,
        0,
        32,
        32,
    ));
    ok(finish(&mut probe, 0))
}

// A second implementation. Never synthesize the expected order from the driver.
struct Trace<'a> {
    reads: std::vec::IntoIter<Result<Bus, Fault>>,
    calls: &'a RefCell<Vec<Option<Command>>>,
    launch: Result<(), Fault>,
}

impl ReadPort for Trace<'_> {
    fn observe(&mut self) -> Result<Bus, Fault> {
        self.calls.borrow_mut().push(None);
        self.reads
            .next()
            .unwrap_or_else(|| panic!("unexpected observation"))
    }

    fn issue(&mut self, command: Command) -> Result<(), Fault> {
        self.calls.borrow_mut().push(Some(command));
        self.launch
    }
}

fn trace<'a>(calls: &'a RefCell<Vec<Option<Command>>>, observations: &[Bus]) -> Trace<'a> {
    Trace {
        calls,
        reads: observations
            .iter()
            .copied()
            .map(Ok)
            .collect::<Vec<_>>()
            .into_iter(),
        launch: Ok(()),
    }
}

const SR: Bus = Bus::Complete(Reply::Status1(STATUS[0]));
const PART: Bus = Bus::Complete(Reply::Jedec(ID));
const SR2: Bus = Bus::Complete(Reply::Status2(STATUS[1]));
const GOOD: [Bus; 9] = [
    Bus::Idle,
    SR,
    Bus::Idle,
    PART,
    Bus::Idle,
    SR2,
    Bus::Idle,
    SR,
    Bus::Idle,
];

#[test]
fn qspi_only_status_and_identity_after_cache_and_nor_idle() {
    let calls = RefCell::default();
    let mut obs = vec![
        Bus::CacheBusy,
        Bus::ControllerBusy,
        Bus::Idle,
        Bus::ControllerBusy,
        Bus::Complete(Reply::Status1(1)),
    ];
    obs.extend(GOOD);
    obs.insert(obs.len() - 1, Bus::CacheBusy);
    let mut p = ok(Probe::new(
        trace(&calls, &obs),
        PROFILE,
        u32::MAX - 3,
        32,
        32,
    ));
    let id = ok(finish(&mut p, u32::MAX - 3));
    assert_eq!(
        (id.jedec(), id.status(), id.geometry()),
        (ID, STATUS, PROFILE.geometry)
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .flatten()
            .map(|v| *v as u8)
            .collect::<Vec<_>>(),
        [5, 5, 0x9f, 0x35, 5]
    );
    assert_eq!(calls.borrow().len(), obs.len() + 5);
    assert_eq!(p.step(200), Ok(Some(id)));
    assert_eq!(calls.borrow().len(), obs.len() + 5);
}

#[test]
fn qspi_rejects_bad_profiles_before_io() {
    let calls = RefCell::default();
    let reject = |profile, ticks, steps, expected| {
        let p = Probe::new(trace(&calls, &[]), profile, 0, ticks, steps);
        assert_eq!(p.err(), Some(expected));
    };
    for (ticks, steps) in [(0, 1), (1, 0), (1 << 31, 1)] {
        reject(PROFILE, ticks, steps, Error::Budget);
    }
    for jedec in [
        [0; 3],
        [255; 3],
        [0x20, 0x40, 19],
        [0xef, 255, 19],
        [0xef, 0x40, 32],
        [0xef, 0x40, 25],
        [0xef, 0x40, 18],
    ] {
        reject(Profile { jedec, ..PROFILE }, 1, 1, Error::Profile);
    }
    for (capacity, page, sector) in [
        (0, 256, 4096),
        (SIZE, 0, 4096),
        (SIZE, 512, 4096),
        (SIZE, 256, 0),
        (SIZE, 256, 8192),
        (SIZE - 1, 256, 4096),
        (SIZE * 2, 256, 4096),
    ] {
        reject(
            Profile {
                geometry: Geometry {
                    capacity,
                    page,
                    sector,
                },
                ..PROFILE
            },
            1,
            1,
            Error::Profile,
        );
    }
    for status in [[1, 2], [2, 0], [0, 255]] {
        reject(Profile { status, ..PROFILE }, 1, 1, Error::Profile);
    }
    assert!(calls.borrow().is_empty());
}

#[test]
fn qspi_invalid_exclusions_never_reach_the_port() {
    let calls = RefCell::default();
    for ranges in [
        [BASE - 1..BASE, APP..END],
        [BASE..APP, END..BASE + SIZE + 1],
        [BASE..APP, APP - 1..END],
        [BASE..APP, END..END],
        [APP..END, BASE..APP],
        [
            APP..END,
            std::ops::Range {
                start: END,
                end: APP,
            },
        ],
    ] {
        let bad = Profile {
            protected: &ranges,
            ..PROFILE
        };
        assert_eq!(
            Probe::new(trace(&calls, &[]), bad, 0, 8, 8).err(),
            Some(Error::Protection)
        );
    }
    assert!(calls.borrow().is_empty());
}

#[test]
fn qspi_full_span_protection_and_boot_are_symmetric() {
    let id = identify(PROFILE);
    assert_eq!(id.offset(APP, END - APP), Ok(65536));
    assert_eq!(id.address(65536, END - APP), Ok(APP));
    for (addr, len) in [
        (BASE, 1),
        (APP - 1, 2),
        (END - 1, 2),
        (END, 1),
        (BASE + SIZE - 1, 1),
        (BASE, SIZE),
    ] {
        assert_eq!(id.offset(addr, len), Err(Error::Protected));
        assert_eq!(id.address(addr - BASE, len), Err(Error::Protected));
    }
    let bare = identify(Profile {
        protected: &[],
        ..PROFILE
    });
    assert_eq!(bare.offset(BASE + 4095, 2), Err(Error::Protected));
    assert_eq!(bare.offset(BASE + 4096, 1), Ok(4096));
    assert_eq!(bare.address(SIZE - 1, 1), Ok(BASE + SIZE - 1));
    let hole = identify(Profile {
        protected: &[APP..APP + 1, END..END + 1],
        ..PROFILE
    });
    assert_eq!(hole.offset(APP - 5, 10), Err(Error::Protected));
    assert_eq!(hole.offset(APP + 1, END - APP - 1), Ok(APP + 1 - BASE));
}

#[test]
fn qspi_no_truncation_at_24_bits_or_integer_wrap() {
    let top = 1 << 24;
    let id = identify(Profile {
        jedec: [0xc8, 0x40, 24],
        geometry: Geometry {
            capacity: top,
            ..PROFILE.geometry
        },
        protected: &[],
        ..PROFILE
    });
    assert_eq!(id.offset(BASE + top - 1, 1), Ok(0xff_ffff));
    assert_eq!(id.address(0xff_ffff, 1), Ok(BASE + top - 1));
    for (offset, len) in [
        (top, 1),
        (top - 1, 2),
        (top + 65536, 4),
        (65536, 0),
        (65536, u32::MAX),
        (u32::MAX, 2),
    ] {
        assert_eq!(id.address(offset, len), Err(Error::Bounds));
        assert_eq!(
            id.offset(BASE.saturating_add(offset), len),
            Err(Error::Bounds)
        );
    }
    assert_eq!(id.offset(65536, 1), Err(Error::Bounds));
}

#[test]
fn qspi_model_returns_only_verified_immutable_ranges() {
    let mut bytes = vec![0x5a; SIZE as usize];
    bytes[65_791..65_794].copy_from_slice(&[1, 3, 5]);
    let id = identify(PROFILE);
    assert_eq!(id.view(&bytes, APP + 255, 3), Ok(&[1, 3, 5][..]));
    assert_eq!(id.view(&bytes, END - 1, 2), Err(Error::Protected));
    for image in [&bytes[..32], &bytes[..bytes.len() - 1]] {
        assert_eq!(id.view(image, APP, 1), Err(Error::Bounds));
    }
}

#[test]
fn qspi_exact_identity_and_both_protection_bytes_must_match() {
    for (part, status, err) in [
        ([0; 3], STATUS, Error::Identity),
        ([255; 3], STATUS, Error::Identity),
        ([0xc8, 0x40, 19], STATUS, Error::Identity),
        ([0xef, 0x41, 19], STATUS, Error::Identity),
        ([0xef, 0x40, 18], STATUS, Error::Identity),
        ([19, 0x40, 0xef], STATUS, Error::Identity),
        (ID, [0, 2], Error::Status),
        (ID, [4, 0], Error::Status),
        (ID, [6, 2], Error::Status),
    ] {
        let mut p = ok(Probe::new(Model::new(part, status, 0), PROFILE, 0, 32, 32));
        assert_eq!(finish(&mut p, 0), Err(err));
        assert_eq!(p.step(50), Err(err));
    }
}

#[test]
fn qspi_nor_busy_waits_only_within_both_budgets() {
    let mut delayed = ok(Probe::new(Model::new(ID, STATUS, 2), PROFILE, 0, 40, 40));
    assert_eq!(ok(finish(&mut delayed, 0)).jedec(), ID);
    let mut stuck = ok(Probe::new(
        Model::new(ID, STATUS, u32::MAX),
        PROFILE,
        0,
        100,
        20,
    ));
    for _ in 1..20 {
        assert_eq!(stuck.step(0), Ok(None));
    }
    assert_eq!(stuck.step(0), Err(Error::Timeout(Wait::Flash)));
    assert_eq!(stuck.step(1), Err(Error::Timeout(Wait::Flash)));
}

#[test]
fn qspi_deadline_excludes_late_completion_and_repeated_commands() {
    let calls = RefCell::default();
    let mut p = ok(Probe::new(trace(&calls, &GOOD), PROFILE, u32::MAX, 2, 64));
    assert_eq!(p.step(0), Ok(None));
    for tick in [1, 2, 3] {
        assert_eq!(p.step(tick), Err(Error::Timeout(Wait::Completion)));
    }
    assert_eq!(calls.into_inner(), [None, Some(Command::Status1)]);
}

#[test]
fn qspi_cache_controller_and_final_drain_are_bounded() {
    for (obs, reason) in [
        (vec![Bus::CacheBusy], Wait::Cache),
        (vec![Bus::ControllerBusy], Wait::Controller),
        (vec![Bus::Idle, Bus::ControllerBusy], Wait::Controller),
        ([&GOOD[..8], &[Bus::CacheBusy]].concat(), Wait::Cache),
    ] {
        let calls = RefCell::default();
        let mut p = ok(Probe::new(
            trace(&calls, &obs),
            PROFILE,
            0,
            32,
            u32::try_from(obs.len()).unwrap_or_default(),
        ));
        assert_eq!(finish(&mut p, 0), Err(Error::Timeout(reason)));
        let count = calls.borrow().len();
        assert_eq!(p.step(0), Err(Error::Timeout(reason)));
        assert_eq!(calls.borrow().len(), count);
    }
}

#[test]
fn qspi_lost_duplicate_wrong_and_changed_replies_isolate() {
    for (idx, wrong, err) in [
        (0, SR, Error::Sequence),
        (1, Bus::Idle, Error::Sequence),
        (3, SR2, Error::Sequence),
        (4, PART, Error::Sequence),
        (5, SR, Error::Sequence),
        (7, Bus::Complete(Reply::Status1(1)), Error::Status),
        (7, Bus::Complete(Reply::Status1(0)), Error::Status),
        (8, SR, Error::Sequence),
    ] {
        let mut obs = GOOD;
        obs[idx] = wrong;
        let calls = RefCell::default();
        let mut p = ok(Probe::new(trace(&calls, &obs), PROFILE, 0, 32, 32));
        assert_eq!(finish(&mut p, 0), Err(err));
        assert_eq!(p.step(0), Err(err));
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|entry| entry.is_none())
                .count(),
            idx + 1
        );
    }
}

#[test]
fn qspi_first_failure_prevents_reissue_or_stale_success() {
    for fault in [
        Fault::Fifo,
        Fault::Controller,
        Fault::Cache,
        Fault::Ownership,
    ] {
        for index in 0..GOOD.len() {
            let calls = RefCell::default();
            let mut port = trace(&calls, &GOOD);
            port.reads.as_mut_slice()[index] = Err(fault);
            let mut p = ok(Probe::new(port, PROFILE, 0, 32, 32));
            assert_eq!(finish(&mut p, 0), Err(Error::Port(fault)));
            let n = calls.borrow().len();
            assert_eq!(p.step(200), Err(Error::Port(fault)));
            assert_eq!(calls.borrow().len(), n);
        }
        let calls = RefCell::default();
        let mut port = trace(&calls, &GOOD);
        port.launch = Err(fault);
        let mut p = ok(Probe::new(port, PROFILE, 0, 32, 32));
        assert_eq!(finish(&mut p, 0), Err(Error::Port(fault)));
        assert_eq!(p.step(0), Err(Error::Port(fault)));
        assert_eq!(calls.into_inner(), [None, Some(Command::Status1)]);
    }
}

// Exactly nine observations finish on the final permitted step. A late
// observation must not publish an earlier ID.
#[test]
fn qspi_last_idle_is_required_even_after_matching_id() {
    for budget in [8, 9] {
        let calls = RefCell::default();
        let mut p = ok(Probe::new(trace(&calls, &GOOD), PROFILE, 0, 9, budget));
        if budget == 8 {
            assert_eq!(finish(&mut p, 0), Err(Error::Timeout(Wait::Admission)));
        } else {
            assert_eq!(ok(finish(&mut p, 0)).status(), STATUS);
        }
        assert_eq!(
            calls
                .borrow()
                .iter()
                .filter(|event| event.is_none())
                .count(),
            budget as usize
        );
    }
}

#[test]
fn qspi_model_refuses_busy_id_and_overlapping_launches() {
    let mut port = Model::new(ID, STATUS, 1);
    assert_eq!(port.issue(Command::Jedec), Err(Fault::Controller));
    assert_eq!(port.issue(Command::Status1), Ok(()));
    assert_eq!(port.issue(Command::Status2), Err(Fault::Controller));
    assert_eq!(port.observe(), Ok(Bus::Complete(Reply::Status1(5))));
    assert_eq!(port.observe(), Ok(Bus::Idle));
    assert_eq!(port.issue(Command::Status1), Ok(()));
    assert_eq!(port.observe(), Ok(SR));
}

#[test]
fn qspi_isolation_survives_faults_at_each_command_boundary() {
    struct Inject {
        port: Model,
        fail_at: u32,
        commands: u32,
    }
    impl ReadPort for Inject {
        fn observe(&mut self) -> Result<Bus, Fault> {
            self.port.observe()
        }
        fn issue(&mut self, c: Command) -> Result<(), Fault> {
            self.port.issue(c)?;
            self.commands += 1;
            if self.commands == self.fail_at {
                Err(Fault::Ownership)
            } else {
                Ok(())
            }
        }
    }
    for fail_at in 1..=4 {
        let port = Inject {
            port: Model::new(ID, STATUS, 0),
            fail_at,
            commands: 0,
        };
        let mut p = ok(Probe::new(port, PROFILE, 0, 32, 32));
        assert_eq!(finish(&mut p, 0), Err(Error::Port(Fault::Ownership)));
        for tick in 32..40 {
            assert_eq!(p.step(tick), Err(Error::Port(Fault::Ownership)));
        }
        // A distinct model represents a fresh owner after external reset.
        assert_eq!(identify(PROFILE).jedec(), ID);
    }
}

#[test]
fn qspi_last_observation_cannot_start_an_uncollectable_read() {
    for obs in [
        vec![Bus::Idle],
        vec![Bus::CacheBusy, Bus::Idle],
        vec![Bus::Idle, SR, Bus::Idle],
    ] {
        let calls = RefCell::default();
        let mut p = ok(Probe::new(
            trace(&calls, &obs),
            PROFILE,
            0,
            32,
            u32::try_from(obs.len()).unwrap_or_default(),
        ));
        assert!(matches!(finish(&mut p, 0), Err(Error::Timeout(_))));
        assert_eq!(calls.borrow().last(), Some(&None));
        assert_eq!(
            calls.borrow().iter().flatten().count(),
            usize::from(obs.len() == 3)
        );
    }
}
