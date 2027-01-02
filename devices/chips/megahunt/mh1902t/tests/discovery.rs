//! First contact uses a reviewed command contract, never an inferred part.
#![cfg(feature = "qspi-discovery")]

use mh1902t_chip::peripherals::qspi::{
    BASE, Bus, Command, Error, Fault, Geometry, Model, Profile, ReadPort, Reply, Wait,
    discovery::{Baseline, Device, Discovery, Failure, Snapshot},
};
use std::cell::RefCell;

const ID: [u8; 3] = [0xef, 0x40, 19];
const PART: Profile<'static> = Profile {
    jedec: ID,
    geometry: Geometry {
        capacity: 524_288,
        sector: 4096,
        page: 256,
    },
    status: [4, 2],
    protected: &[BASE + 4096..BASE + 8192, BASE + 32768..BASE + 65536],
};
const COMMON: Baseline = Baseline::Reviewed111;
const DEVICES: &[Device<'static>] = &[
    Device::IdentityOnly([0xc2, 0x20, 18]),
    Device::Reviewed35(PART),
];

fn accepted<T>(v: Result<T, Failure>) -> T {
    match v {
        Ok(t) => t,
        Err(e) => panic!("{e:?}"),
    }
}

fn finish(p: &mut Discovery<'_, impl ReadPort>, start: u32) -> Result<Snapshot, Failure> {
    for offset in 0..80 {
        if let Some(value) = p.step(start.wrapping_add(offset))? {
            return Ok(value);
        }
    }
    panic!("unbounded discovery")
}

struct Trace<'a> {
    calls: &'a RefCell<Vec<Option<Command>>>,
    port: Model,
}

impl ReadPort for Trace<'_> {
    fn observe(&mut self) -> Result<Bus, Fault> {
        self.calls.borrow_mut().push(None);
        self.port.observe()
    }
    fn issue(&mut self, command: Command) -> Result<(), Fault> {
        self.calls.borrow_mut().push(Some(command));
        self.port.issue(command)
    }
}

#[test]
fn discovery_matches_reviewed_part_and_rechecks_id_before_sr2() {
    let calls = RefCell::default();
    let start = u32::MAX - 6;
    let port = Trace {
        calls: &calls,
        port: Model::new(ID, [4, 2], 1),
    };
    let mut probe = accepted(Discovery::new(port, COMMON, DEVICES, start, 15, 15));
    let found = accepted(finish(&mut probe, start));
    assert_eq!(
        (found.jedec(), found.geometry(), found.status()),
        (ID, PART.geometry, [4, 2])
    );
    assert_eq!(probe.observed_jedec(), Some(ID));
    assert_eq!(
        calls
            .borrow()
            .iter()
            .flatten()
            .map(|c| *c as u8)
            .collect::<Vec<_>>(),
        [5, 5, 0x9f, 5, 0x9f, 0x35, 5]
    );
    assert_eq!(probe.step(987), Ok(Some(found)));
    assert_eq!(calls.borrow().len(), 15 + 7);
}

#[test]
fn discovery_unknown_or_incompatible_id_stops_before_sr2() {
    for (id, error) in [
        ([0; 3], Failure::InvalidId),
        ([255; 3], Failure::InvalidId),
        ([19, 0x40, 0xef], Failure::UnknownId),
        ([0x20, 0x40, 19], Failure::UnknownId),
        ([0xef, 0x41, 19], Failure::UnknownId),
        ([0xef, 0x40, 20], Failure::UnknownId),
        ([0xc2, 0x20, 18], Failure::UnsupportedStatus),
    ] {
        let calls = RefCell::default();
        let port = Trace {
            calls: &calls,
            port: Model::new(id, [4, 2], 0),
        };
        let mut probe = accepted(Discovery::new(port, COMMON, DEVICES, 0, 20, 20));
        assert_eq!(finish(&mut probe, 0), Err(error));
        assert_eq!(probe.observed_jedec(), Some(id));
        assert_eq!(probe.step(99), Err(error));
        assert_eq!(
            *calls.borrow(),
            [
                None,
                Some(Command::Status1),
                None,
                None,
                Some(Command::Jedec),
                None
            ]
        );
    }
}

#[test]
fn discovery_refuses_unreviewed_mode_or_ambiguous_catalog_before_io() {
    let calls = RefCell::default();
    let reject = |mode, catalog: &[Device<'_>], expected| {
        let port = Trace {
            calls: &calls,
            port: Model::new(ID, [4, 2], 0),
        };
        assert_eq!(
            Discovery::new(port, mode, catalog, 0, 10, 10).err(),
            Some(expected)
        );
    };
    reject(Baseline::Unverified, DEVICES, Failure::Baseline);
    reject(
        COMMON,
        &[DEVICES[1], Device::IdentityOnly(ID)],
        Failure::Catalog,
    );
    reject(COMMON, &[Device::IdentityOnly([0; 3])], Failure::Catalog);
    reject(
        COMMON,
        &[Device::Reviewed35(Profile {
            jedec: [0xc2, 0x20, 19],
            ..PART
        })],
        Failure::UnsupportedStatus,
    );
    reject(
        COMMON,
        &[Device::Reviewed35(Profile {
            jedec: [0xef, 0x40, 18],
            ..PART
        })],
        Failure::Check(Error::Profile),
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn discovery_budget_is_shared_and_terminal_observations_are_not_retried() {
    for (ticks, steps) in [(0, 1), (1, 0), (1 << 31, 40)] {
        let calls = RefCell::default();
        let port = Trace {
            calls: &calls,
            port: Model::new(ID, [4, 2], 0),
        };
        assert_eq!(
            Discovery::new(port, COMMON, DEVICES, 0, ticks, steps).err(),
            Some(Failure::Check(Error::Budget))
        );
        assert!(calls.borrow().is_empty());
    }
    for cut in 1..13 {
        for clock in [true, false] {
            let start = u32::MAX - 2;
            let calls = RefCell::default();
            let port = Trace {
                calls: &calls,
                port: Model::new(ID, [4, 2], 0),
            };
            let (ticks, steps) = if clock { (cut, 35) } else { (35, cut) };
            let mut p = accepted(Discovery::new(port, COMMON, DEVICES, start, ticks, steps));
            let mut result = Ok(None);
            for i in 0..=cut {
                result = p.step(if clock { start.wrapping_add(i) } else { start });
            }
            assert!(matches!(result, Err(Failure::Check(Error::Timeout(_)))));
            let before = calls.borrow().len();
            assert_eq!(p.step(start), result);
            assert_eq!(calls.borrow().len(), before);
            assert_eq!(
                calls.borrow().iter().filter(|x| x.is_none()).count(),
                cut as usize
            );
            if !clock {
                assert_eq!(calls.borrow().last(), Some(&None));
            }
        }
    }
}

#[test]
fn discovery_bad_first_status_and_stuck_wip_fail_closed() {
    for (sr, expected) in [
        (255, Error::Status),
        (2, Error::Status),
        (3, Error::Status),
        (1, Error::Timeout(Wait::Flash)),
        (0, Error::Status),
    ] {
        let calls = RefCell::default();
        let port = Trace {
            calls: &calls,
            port: Model::new(ID, [sr, 2], 0),
        };
        let mut p = accepted(Discovery::new(port, COMMON, DEVICES, 0, 20, 6));
        assert_eq!(finish(&mut p, 0), Err(Failure::Check(expected)));
        assert!(!calls.borrow().contains(&Some(Command::Status2)));
        if sr != 0 {
            assert!(!calls.borrow().contains(&Some(Command::Jedec)));
        }
    }
}

struct Distortion<'a> {
    calls: &'a RefCell<Vec<Command>>,
    changed: Reply,
    pending: Option<Command>,
    at: usize,
}

impl ReadPort for Distortion<'_> {
    fn observe(&mut self) -> Result<Bus, Fault> {
        let Some(command) = self.pending.take() else {
            return Ok(Bus::Idle);
        };
        let reply = match command {
            Command::Status1 => Reply::Status1(4),
            Command::Jedec => Reply::Jedec(ID),
            Command::Status2 => Reply::Status2(2),
        };
        Ok(Bus::Complete(if self.calls.borrow().len() == self.at {
            self.changed
        } else {
            reply
        }))
    }
    fn issue(&mut self, c: Command) -> Result<(), Fault> {
        self.calls.borrow_mut().push(c);
        self.pending = Some(c);
        Ok(())
    }
}

#[test]
fn discovery_status_or_id_change_after_first_contact_is_terminal() {
    for (at, changed, error) in [
        (1, Reply::Jedec(ID), Error::Sequence),
        (2, Reply::Status1(4), Error::Sequence),
        (3, Reply::Status1(5), Error::Status),
        (3, Reply::Status1(3), Error::Status),
        (3, Reply::Status1(0), Error::Status),
        (4, Reply::Jedec([0xef, 0x40, 18]), Error::Identity),
        (5, Reply::Status2(0), Error::Status),
        (6, Reply::Status1(4 | 1), Error::Status),
    ] {
        let calls = RefCell::default();
        let port = Distortion {
            calls: &calls,
            changed,
            pending: None,
            at,
        };
        let mut p = accepted(Discovery::new(port, COMMON, DEVICES, 0, 40, 40));
        assert_eq!(
            finish(&mut p, 0),
            Err(Failure::Check(error)),
            "at {at}: {changed:?}"
        );
        assert_eq!(p.step(0), Err(Failure::Check(error)));
        assert_eq!(calls.borrow().len(), at);
    }
}

#[test]
fn discovery_empty_catalog_retains_only_untrusted_evidence_and_redacts_debug() {
    let mut p = accepted(Discovery::new(
        Model::new(ID, [4, 2], 0),
        COMMON,
        &[],
        0,
        10,
        10,
    ));
    assert_eq!(p.observed_jedec(), None);
    assert_eq!(finish(&mut p, 0), Err(Failure::UnknownId));
    assert_eq!(p.observed_jedec(), Some(ID));
    let mut verified = accepted(Discovery::new(
        Model::new(ID, [4, 2], 0),
        COMMON,
        DEVICES,
        0,
        20,
        20,
    ));
    let report = accepted(finish(&mut verified, 0));
    let text = format!("{p:?}{DEVICES:?}{report:?}");
    assert!(!text.contains("239") && !text.contains("524288") && !text.contains("[4, 2]"));
}

use mh1902t_chip::peripherals::qspi::discovery::registers::{Bank, Sample};

fn count(n: usize) -> u32 {
    let Ok(value) = u32::try_from(n) else {
        panic!("trace exceeds u32")
    };
    value
}

const IDLE: Sample = Sample {
    flags: 1,
    recheck: 1,
    tag: 0,
    frame: 0,
    data: 0,
};
const fn done(tag: u32, frame: u32, data: u32) -> Sample {
    Sample {
        flags: 9,
        recheck: 0,
        tag,
        frame,
        data,
    }
}
const SAMPLES: [Sample; 13] = [
    IDLE,
    done(1, 0x805, 4),
    IDLE,
    done(2, 0x189f, 0x0013_40ef),
    IDLE,
    done(3, 0x805, 4),
    IDLE,
    done(4, 0x189f, 0x0013_40ef),
    IDLE,
    done(5, 0x835, 2),
    IDLE,
    done(6, 0x805, 4),
    IDLE,
];

fn replay(samples: &[Sample], ticks: u32, steps: u32) -> (Result<Snapshot, Failure>, usize, u32) {
    replay_with_ticks(samples, ticks, steps, 0..80)
}

fn replay_with_ticks(
    samples: &[Sample],
    ticks: u32,
    steps: u32,
    timeline: impl IntoIterator<Item = u32>,
) -> (Result<Snapshot, Failure>, usize, u32) {
    let mut bank = Bank::new(samples);
    let result = {
        let Ok(port) = bank.claim() else {
            panic!("first owner")
        };
        let mut p = accepted(Discovery::new(port, COMMON, DEVICES, 0, ticks, steps));
        let mut report = Ok(None);
        for now in timeline {
            report = p.step(now);
            if report != Ok(None) {
                break;
            }
        }
        let report = match report {
            Ok(Some(snapshot)) => Ok(snapshot),
            Ok(None) => panic!("unbounded register sequence"),
            Err(error) => Err(error),
        };
        assert_eq!(p.step(999), report.map(Some));
        report
    };
    assert_eq!(bank.claim().err(), Some(Fault::Ownership));
    (result, bank.observed(), bank.issued())
}

#[test]
fn registers_accept_fresh_wire_order_only_and_preserve_exclusivity() {
    let (snapshot, reads, reads_issued) = replay(&SAMPLES, 13, 13);
    assert_eq!(accepted(snapshot).jedec(), ID);
    assert_eq!((reads, reads_issued), (13, 6));
    let mut bank = Bank::new(&SAMPLES);
    {
        let Ok(port) = bank.claim() else {
            panic!("first owner")
        };
        let mut probe = accepted(Discovery::new(port, COMMON, DEVICES, 0, 15, 15));
        assert_eq!(probe.step(0), Ok(None));
    }
    assert_eq!((bank.observed(), bank.issued()), (1, 1));
    assert_eq!(bank.claim().err(), Some(Fault::Ownership));
}

#[test]
fn registers_isolate_every_fault_and_recheck_admission_before_issue() {
    for (flags, error) in [
        (0, Fault::Ownership),
        (17, Fault::Fifo),
        (33, Fault::Cache),
        (65, Fault::Controller),
        (129, Fault::Controller),
        (0xffff_ffff, Fault::Fifo),
    ] {
        for i in 0..SAMPLES.len() {
            let mut samples = SAMPLES;
            samples[i].flags = (samples[i].flags & !1) | flags;
            let (result, reads, commands) = replay(&samples, 32, 32);
            assert_eq!(
                result,
                Err(Failure::Check(Error::Port(error))),
                "step {i} flags {flags}"
            );
            assert_eq!((reads, commands), (i + 1, count(i.div_ceil(2))));
        }
    }
    for (flags, error) in [
        (0, Fault::Ownership),
        (3, Fault::Cache),
        (5, Fault::Controller),
        (9, Fault::Controller),
        (17, Fault::Fifo),
    ] {
        for i in (0..12).step_by(2) {
            let mut samples = SAMPLES;
            samples[i].recheck = flags;
            let (result, reads, commands) = replay(&samples, 32, 32);
            assert_eq!(result, Err(Failure::Check(Error::Port(error))));
            assert_eq!((reads, commands), (i + 1, count(i / 2)));
        }
    }
}

#[test]
fn registers_reject_stale_duplicate_reserved_and_nonread_frames() {
    for (i, replace) in [
        (0, SAMPLES[1]),
        (4, SAMPLES[3]),
        (12, SAMPLES[11]),
        (5, done(1, 0x805, 4)),
        (9, done(5, 0x805, 2)),
        (3, done(2, 0x089f, 0xef)),
        (3, done(2, 0x189f, 0xff13_40ef)),
        (9, done(5, 0x835, 0x102)),
        (
            1,
            Sample {
                flags: 13,
                ..SAMPLES[1]
            },
        ),
        (
            5,
            Sample {
                flags: 11,
                ..SAMPLES[5]
            },
        ),
        (0, Sample { data: 5, ..IDLE }),
        (
            3,
            Sample {
                flags: 1,
                ..SAMPLES[3]
            },
        ),
    ] {
        let mut samples = SAMPLES;
        samples[i] = replace;
        let (answer, observations, issued) = replay(&samples, 32, 32);
        assert_eq!(answer, Err(Failure::Check(Error::Port(Fault::Controller))));
        assert_eq!((observations, issued), (i + 1, count(i.div_ceil(2))));
    }
    for opcode in [0x01, 0x02, 0x06, 0x20, 0x60, 0x66, 0x99, 0xc7, 0xd8, 0xff] {
        let mut samples = SAMPLES;
        samples[1].frame = 0x800 | opcode;
        assert_eq!(
            replay(&samples, 32, 32),
            (Err(Failure::Check(Error::Port(Fault::Controller))), 2, 1)
        );
    }
}

#[test]
fn registers_timeout_disallows_late_data_even_with_a_frozen_clock() {
    for (flags, wait) in [(3, Wait::Cache), (5, Wait::Controller)] {
        for at in [0, 1, 3, 9, 12] {
            let mut script = SAMPLES.to_vec();
            script.splice(
                at..at,
                [Sample {
                    flags,
                    recheck: 0,
                    ..IDLE
                }; 3],
            );
            for (ticks, steps) in [(32, at + 3), (at + 3, 32)] {
                let outcome = if ticks == 32 {
                    // The final budgeted observation must terminate even
                    // when the tick never advances. Do not give it a grace step.
                    replay_with_ticks(&script, count(ticks), count(steps), vec![0; steps])
                } else {
                    replay(&script, count(ticks), count(steps))
                };
                assert_eq!(
                    outcome,
                    (
                        Err(Failure::Check(Error::Timeout(wait))),
                        at + 3,
                        count(at.div_ceil(2))
                    )
                );
            }
            assert!(replay(&script, 32, 32).0.is_ok());
        }
    }
}

#[test]
fn registers_latch_access_misuse_and_never_reuse_a_claim() {
    for misuse in [0, 1, 2] {
        let mut bank = Bank::new(&SAMPLES[..1]);
        {
            let Ok(mut port) = bank.claim() else {
                panic!("port")
            };
            assert_eq!(format!("{port:?}"), "Port { .. }");
            if misuse != 0 {
                assert_eq!(port.observe(), Ok(Bus::Idle));
                assert_eq!(port.issue(Command::Status1), Ok(()));
            }
            if misuse == 2 {
                assert_eq!(port.observe(), Err(Fault::Controller));
            }
            assert_eq!(format!("{port:?}"), "Port { .. }");
            assert_eq!(port.issue(Command::Jedec), Err(Fault::Controller));
            assert_eq!(port.observe(), Err(Fault::Controller));
        }
        assert_eq!(bank.issued(), u32::from(misuse != 0));
        assert_eq!(bank.observed(), usize::from(misuse != 0));
        assert_eq!(bank.claim().err(), Some(Fault::Ownership));
    }
    assert!(!format!("{:?}{:?}", Bank::new(&SAMPLES), SAMPLES[3]).contains("data"));
}

#[test]
fn discovery_checks_all_profiles_even_after_a_valid_match() {
    let later = Profile {
        jedec: [0xef, 0x42, 19],
        ..PART
    };
    for (entry, error) in [
        (
            Device::Reviewed35(Profile {
                status: [2, 2],
                ..later
            }),
            Error::Profile,
        ),
        (
            Device::Reviewed35(Profile {
                geometry: Geometry {
                    page: 512,
                    ..PART.geometry
                },
                ..later
            }),
            Error::Profile,
        ),
        (
            Device::Reviewed35(Profile {
                protected: &[BASE..BASE + 8192, BASE + 4096..BASE + 16384],
                ..later
            }),
            Error::Protection,
        ),
    ] {
        let bank = Model::new(ID, [4, 2], 0);
        assert_eq!(
            Discovery::new(bank, COMMON, &[DEVICES[1], entry], 0, 16, 16).err(),
            Some(Failure::Check(error))
        );
    }
    let bank = Model::new(ID, [4, 2], 0);
    assert_eq!(
        Discovery::new(bank, COMMON, &[DEVICES[1], DEVICES[0]], 0, 16, 16).err(),
        Some(Failure::Catalog)
    );
}
