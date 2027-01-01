//! Synthetic NOR. No physical port, bus commands or wall clock.
#![cfg(feature = "qspi-model")]

use mh1902t_chip::peripherals::qspi::{
    BASE, Geometry, Identification, Model, Probe, Profile,
    offline::{Block, Budget, Edge, Error, Fault, Image, Kind, Request, Span, Uart, Window},
};
const A: u32 = BASE + 0x40000;
const S: u32 = 4096;

fn ok<T, E: core::fmt::Debug>(r: Result<T, E>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e:?}"),
    }
}

fn id() -> Identification<'static> {
    const P: Profile<'static> = Profile {
        jedec: [0xef, 0x40, 19],
        geometry: Geometry {
            capacity: 524_288,
            page: 256,
            sector: S,
        },
        status: [4, 2],
        protected: &[BASE + S..A, A + 4 * S..BASE + 524_288],
    };
    let mut p = ok(Probe::new(Model::new(P.jedec, P.status, 0), P, 0, 64, 64));
    for n in 0..64 {
        if let Some(i) = ok(p.step(n)) {
            return i;
        }
    }
    panic!("no identification")
}

fn limits() -> Budget {
    Budget {
        resident: true,
        independent_clock: true,
        program_us: 20,
        erase_us: 220,
        overhead_us: 10,
        tick_us: 999,
        monitor_us: 2000,
        watchdog_us: 4000,
        uart: [Uart::Receiving {
            baud: 115_200,
            free: 16,
        }; 2],
        edges: [Edge::Live {
            spacing_us: 1500,
            pending: false,
        }; 2],
    }
}

fn window() -> Window {
    Window::new(limits())
}

fn erased() -> Image<8192> {
    let mut m = Image::new(A, A..A + 2 * S);
    let mut w = window();
    {
        let mut plan = ok(m.begin(id(), Request::Erase(A..A + 2 * S)));
        for i in 0..2 {
            let r = ok(plan.step(&mut w, Fault::None));
            assert_eq!(
                r,
                Span {
                    kind: Kind::Erase,
                    address: A + i * S,
                    len: S
                }
            );
            assert_eq!(plan.complete(), i == 1);
        }
        assert_eq!(plan.step(&mut w, Fault::Timeout), Err(Error::Finished));
    }
    assert!(m.bytes().iter().all(|b| *b == 0xff));
    m
}

#[test]
fn nor_splits_unaligned_pages_and_sector_crossings() {
    let mut m = erased();
    let payload = std::array::from_fn::<_, 515, _>(|i| i.to_le_bytes()[0]);
    let mut w = window();
    {
        let mut p = ok(m.begin(id(), Request::Program(A + 4095, &payload)));
        let mut pos = 0;
        for n in [1, 256, 256, 2] {
            assert_eq!(
                ok(p.step(&mut w, Fault::None)),
                Span {
                    kind: Kind::Program,
                    address: A + 4095 + pos,
                    len: n
                }
            );
            pos += n;
            assert_eq!(p.verified(), pos);
        }
        assert!(p.complete());
        assert_eq!(p.step(&mut w, Fault::None), Err(Error::Finished));
    }
    assert_eq!(&m.bytes()[4095..4610], &payload);
    assert_eq!((m.bytes()[4094], m.bytes()[4610]), (255, 255));
    assert_eq!(w.spent_us(), 120);
    assert_eq!(m.issued(), 6);
}

#[test]
fn nor_exact_grant_cannot_be_widened_for_erase_or_program() {
    let mut m = Image::<8192>::new(A, A + S..A + 2 * S);
    for r in [
        Request::Erase(A..A + 2 * S),
        Request::Erase(A + S..A + 3 * S),
        Request::Program(A + S - 1, &[0, 0]),
        Request::Program(A + 2 * S - 1, &[0, 0]),
        Request::Program(u32::MAX, &[0]),
        Request::Program(A + S, &[]),
        Request::Erase(A + S..A + S),
        Request::Erase(std::ops::Range {
            start: A + 2 * S,
            end: A + S,
        }),
    ] {
        assert_eq!(m.begin(id(), r).err(), Some(Error::Denied));
    }
    for r in [A + S + 1..A + 2 * S, A + S..A + 2 * S - 1] {
        assert_eq!(
            m.begin(id(), Request::Erase(r)).err(),
            Some(Error::Alignment)
        );
    }
    assert_eq!(m.issued(), 0);
    let mut w = window();
    ok(ok(m.begin(id(), Request::Erase(A + S..A + 2 * S))).step(&mut w, Fault::None));
    ok(ok(m.begin(id(), Request::Program(A + 2 * S - 1, &[7]))).step(&mut w, Fault::None));
    assert!(m.bytes()[..4096].iter().all(|&b| b == 0));
    assert_eq!(m.bytes()[8191], 7);
}

#[test]
fn nor_bad_geometry_boot_protection_and_partial_grants_fail_closed() {
    for (base, grant) in [
        (BASE, BASE..BASE + S),
        (A - S, A - S..A + S),
        (A + 3 * S, A + 3 * S..A + 4 * S + 1),
        (A + 1, A + 1..A + S),
        (A, A..A + 2 * S + 1),
        (A, A - 1..A + S),
        (A, A..A),
        (u32::MAX - 8191, A..A + S),
        (BASE + 524_288, BASE + 524_288..BASE + 524_288 + S),
    ] {
        // Request an in-grant byte, including address BASE for the boot case.
        let address = if base == A - S { A } else { base };
        let mut m = Image::<8192>::new(base, grant);
        assert_eq!(
            m.begin(id(), Request::Program(address, &[0])).err(),
            Some(Error::Denied)
        );
        assert_eq!(m.issued(), 0);
    }
    let mut m = Image::<4095>::new(A, A..A + 1);
    assert_eq!(
        m.begin(id(), Request::Program(A, &[0])).err(),
        Some(Error::Denied)
    );
}

#[test]
fn nor_forbidden_transition_on_last_page_prevents_first_write() {
    let mut m = erased();
    let mut w = window();
    ok(ok(m.begin(id(), Request::Program(A + 512, &[0x30]))).step(&mut w, Fault::None));
    let mut bad = [0x10; 514];
    bad[512] = 0x31;
    assert_eq!(
        m.begin(id(), Request::Program(A, &bad)).err(),
        Some(Error::NeedsErase)
    );
    assert_eq!(m.issued(), 3);
    assert!(m.bytes()[..512].iter().all(|&b| b == 255));
    ok(ok(m.begin(id(), Request::Program(A + 512, &[0x10]))).step(&mut w, Fault::None));
    assert_eq!(m.bytes()[512], 0x10);
}

#[test]
fn nor_preissue_faults_change_neither_bytes_nor_window() {
    let mut m = erased();
    let mut w = window();
    {
        let mut p = ok(m.begin(id(), Request::Program(A + 255, &[22, 33])));
        for (fault, error) in [
            (Fault::Busy, Error::NotReady),
            (Fault::Status, Error::NotReady),
            (Fault::PowerCut(2), Error::Injection),
            (Fault::Corrupt(1), Error::Injection),
        ] {
            assert_eq!(p.step(&mut w, fault), Err(error));
            assert_eq!(p.verified(), 0);
        }
    }
    assert_eq!(w.spent_us(), 0);
    assert_eq!(m.issued(), 2);
    assert_eq!(&m.bytes()[255..257], &[255, 255]);
}

#[test]
fn nor_program_cut_every_byte_retains_verified_prefix_and_blocks_reentry() {
    for k in 0..=256 {
        let mut m = erased();
        let mut w = window();
        let error = Error::Uncertain(
            Span {
                kind: Kind::Program,
                address: A + 256,
                len: 256,
            },
            Fault::PowerCut(k),
        );
        {
            let mut p = ok(m.begin(id(), Request::Program(A + 255, &[0x5a; 258])));
            ok(p.step(&mut w, Fault::None));
            assert_eq!(p.step(&mut w, Fault::PowerCut(k)), Err(error));
            assert_eq!(p.verified(), 1);
            assert!(!p.complete());
            assert_eq!(p.step(&mut w, Fault::None), Err(error));
        }
        assert_eq!(
            m.begin(id(), Request::Program(A + 256, &[0x5a; 256])).err(),
            Some(error)
        );
        assert_eq!(
            m.begin(id(), Request::Erase(A + S..A + 2 * S)).err(),
            Some(error)
        );
        assert_eq!(m.issued(), 4);
        assert_eq!(m.bytes()[254], 255);
        assert!(m.bytes()[255..256 + k as usize].iter().all(|&b| b == 0x5a));
        assert!(m.bytes()[256 + k as usize..].iter().all(|&b| b == 255));
    }
}

#[test]
fn nor_sector_cut_blocks_later_sector_even_when_all_bytes_look_erased() {
    for k in 0..=S {
        let mut m = Image::<8192>::new(A, A..A + 2 * S);
        let err = Error::Uncertain(
            Span {
                kind: Kind::Erase,
                address: A,
                len: S,
            },
            Fault::PowerCut(k),
        );
        {
            let mut p = ok(m.begin(id(), Request::Erase(A..A + 2 * S)));
            assert_eq!(p.step(&mut window(), Fault::PowerCut(k)), Err(err));
            assert_eq!(p.step(&mut window(), Fault::None), Err(err));
            assert_eq!(p.verified(), 0);
        }
        assert_eq!(m.begin(id(), Request::Erase(A..A + S)).err(), Some(err));
        assert_eq!(m.issued(), 1);
        assert!(m.bytes()[..k as usize].iter().all(|&b| b == 255));
        assert!(m.bytes()[k as usize..].iter().all(|&b| b == 0));
    }
}

#[test]
fn nor_stale_cache_timeout_and_mismatches_poison_both_operations() {
    for (kind, len) in [(Kind::Program, 256), (Kind::Erase, S)] {
        for fault in [
            Fault::Timeout,
            Fault::Cache,
            Fault::Corrupt(0),
            Fault::Corrupt(len / 2),
            Fault::Corrupt(len - 1),
        ] {
            let mut m = if kind == Kind::Program {
                erased()
            } else {
                Image::new(A, A..A + 2 * S)
            };
            let before = m.issued();
            let request = match kind {
                Kind::Program => Request::Program(A, &[0x22; 256]),
                Kind::Erase => Request::Erase(A..A + S),
            };
            let err = Error::Uncertain(
                Span {
                    kind,
                    address: A,
                    len,
                },
                fault,
            );
            let mut w = window();
            {
                let mut p = ok(m.begin(id(), request));
                assert_eq!(p.step(&mut w, fault), Err(err));
                assert_eq!(p.step(&mut w, Fault::None), Err(err));
                assert!(!p.complete());
            }
            assert_eq!(m.begin(id(), Request::Program(A, &[0])).err(), Some(err));
            assert_eq!(m.issued(), before + 1);
            let value = if kind == Kind::Program { 0x22 } else { 255 };
            if let Fault::Corrupt(i) = fault {
                assert_eq!(m.bytes()[i as usize], value ^ 1);
            } else {
                assert!(m.bytes()[..len as usize].iter().all(|&b| b == value));
            }
        }
    }
}

#[test]
fn nor_boundary_stop_preserves_verified_prefix_without_continuation() {
    let mut m = erased();
    {
        let mut p = ok(m.begin(id(), Request::Program(A + 254, &[1, 2, 3, 4])));
        ok(p.step(&mut window(), Fault::None));
        assert!(!p.complete());
    }
    assert_eq!(m.issued(), 3);
    assert_eq!(&m.bytes()[254..258], &[1, 2, 255, 255]);
    assert!(m.begin(id(), Request::Program(A + 256, &[3, 4])).is_ok());
    assert_eq!(m.issued(), 3);
}

fn blocked(b: Budget, reason: Block) {
    let mut m = Image::<4096>::new(A, A..A + S);
    let mut w = Window::new(b);
    let result = ok(m.begin(id(), Request::Erase(A..A + S))).step(&mut w, Fault::None);
    assert_eq!(result, Err(Error::Blocked(reason)));
    assert_eq!(w.spent_us(), 0);
    assert_eq!(m.issued(), 0);
    assert!(m.bytes().iter().all(|&b| b == 0));
}

#[test]
fn nor_execution_clock_and_unbounded_costs_are_not_admissible() {
    blocked(
        Budget {
            resident: false,
            ..limits()
        },
        Block::Residency,
    );
    blocked(
        Budget {
            independent_clock: false,
            ..limits()
        },
        Block::Timing,
    );
    for (erase_us, overhead_us) in [(0, 10), (10, 0), (u32::MAX, 1)] {
        blocked(
            Budget {
                erase_us,
                overhead_us,
                ..limits()
            },
            Block::Timing,
        );
    }
    let b = Budget {
        program_us: 0,
        ..limits()
    };
    assert_eq!(Window::new(b).assess(Kind::Program), Err(Block::Timing));
    assert_eq!(Window::new(b).assess(Kind::Erase), Ok(230));
}

#[test]
fn nor_each_uart_needs_hardware_headroom_with_an_inflight_character() {
    for i in [0_u8, 1] {
        for (baud, free) in [(115_200, 2), (0, 16), (115_200, 17), (u32::MAX, 16)] {
            let mut b = limits();
            b.uart[usize::from(i)] = Uart::Receiving { baud, free };
            blocked(b, Block::Uart(i + 1));
        }
    }
    let mut b = limits();
    b.uart = [Uart::Receiving {
        baud: 115_200,
        free: 3,
    }; 2];
    assert_eq!(Window::new(b).assess(Kind::Erase), Ok(230));
    b.erase_us = 990;
    b.uart = [Uart::Receiving {
        baud: 115_200,
        free: 11,
    }; 2];
    blocked(b, Block::Uart(1));
    b.uart = [Uart::Receiving {
        baud: 115_200,
        free: 12,
    }; 2];
    blocked(b, Block::Tick);
    b.erase_us = 1990;
    b.uart = limits().uart;
    blocked(b, Block::Uart(1));
}

#[test]
fn nor_either_edge_latch_can_veto_the_blackout() {
    for pin in [0_u8, 1] {
        for (spacing_us, pending) in [(0, false), (230, false), (231, true)] {
            let mut b = limits();
            b.edges[usize::from(pin)] = Edge::Live {
                spacing_us,
                pending,
            };
            blocked(b, Block::Edge(pin));
        }
    }
    assert_eq!(
        Window::new(Budget {
            edges: [Edge::Live {
                spacing_us: 231,
                pending: false
            }; 2],
            ..limits()
        })
        .assess(Kind::Erase),
        Ok(230)
    );
}

#[test]
fn nor_tick_supervision_and_independent_watchdog_require_positive_slack() {
    for n in [0, 229, 230] {
        blocked(
            Budget {
                tick_us: n,
                ..limits()
            },
            Block::Tick,
        );
        blocked(
            Budget {
                watchdog_us: n,
                ..limits()
            },
            Block::Watchdog,
        );
        blocked(
            Budget {
                monitor_us: n,
                ..limits()
            },
            Block::Monitor,
        );
    }
    blocked(
        Budget {
            tick_us: 1001,
            ..limits()
        },
        Block::Tick,
    );
    blocked(
        Budget {
            tick_us: 1000,
            erase_us: 990,
            edges: [Edge::Quiescent; 2],
            uart: [Uart::Quiescent; 2],
            ..limits()
        },
        Block::Tick,
    );
}

#[test]
fn nor_unserviced_pages_share_time_fifo_and_edge_limits() {
    for (budget, block) in [
        (
            Budget {
                tick_us: 60,
                ..limits()
            },
            Block::Tick,
        ),
        (
            Budget {
                edges: [Edge::Live {
                    spacing_us: 60,
                    pending: false,
                }; 2],
                ..limits()
            },
            Block::Edge(0),
        ),
        (
            Budget {
                uart: [Uart::Receiving {
                    baud: 200_000,
                    free: 1,
                }; 2],
                ..limits()
            },
            Block::Uart(1),
        ),
        (
            Budget {
                monitor_us: 60,
                ..limits()
            },
            Block::Monitor,
        ),
        (
            Budget {
                watchdog_us: 60,
                ..limits()
            },
            Block::Watchdog,
        ),
    ] {
        let mut m = erased();
        let mut w = Window::new(budget);
        let mut p = ok(m.begin(id(), Request::Program(A + 255, &[1, 2])));
        ok(p.step(&mut w, Fault::None));
        assert_eq!(p.step(&mut w, Fault::None), Err(Error::Blocked(block)));
        assert_eq!(w.spent_us(), 30);
        assert_eq!(p.verified(), 1);
        assert_eq!(ok(p.step(&mut window(), Fault::None)).address, A + 256);
        assert!(p.complete());
        assert_eq!(&m.bytes()[255..257], &[1, 2]);
        assert_eq!(m.issued(), 4);
    }
}

#[test]
fn nor_diagnostics_do_not_print_storage_or_source_bytes() {
    let mut m = erased();
    let data = [97, 98, 99];
    let r = Request::Program(A, &data);
    let req = format!("{r:?}");
    let mut p = ok(m.begin(id(), r));
    ok(p.step(&mut window(), Fault::None));
    let plan = format!("{p:?}");
    let log = format!("{req} {plan} {m:?}");
    assert!(!log.contains("97, 98, 99"));
    assert!(log.len() < 600);
}
