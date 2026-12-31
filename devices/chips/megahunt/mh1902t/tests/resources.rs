//! Package and route regressions.
use mh1902t_chip::{Conflict, Package, Pad, PinPlan, Route, peripherals::Port, systick_reload};

#[test]
fn numbered_pads_are_package_specific() {
    for (pad, small, large) in [
        (Pad::Pa3, 17, 21),
        (Pad::Pa6, 11, 11),
        (Pad::Pa13, 12, 15),
        (Pad::Pa15, 13, 17),
        (Pad::Pc5, 48, 62),
        (Pad::Pc9, 33, 42),
        #[cfg(any(feature = "gpio", feature = "uart2"))]
        (Pad::Pc10, 34, 43),
        #[cfg(feature = "gpio")]
        (Pad::Pa9, 4, 4),
        #[cfg(feature = "gpio")]
        (Pad::Pd6, 42, 56),
    ] {
        assert_eq!(
            (pad.number(Package::Qfn68), pad.number(Package::Qfn88)),
            (small, large)
        );
    }
    for (pkg, uart, i2c, spi, debug, pwm2) in [
        (
            Package::Qfn68,
            [14, 15],
            [18, 19],
            [22, 23, 24, 25],
            [49, 50, 51, 52, 53],
            [16],
        ),
        (
            Package::Qfn88,
            [18, 19],
            [22, 23],
            [26, 27, 28, 29],
            [63, 64, 65, 66, 67],
            [20],
        ),
    ] {
        for (route, numbers) in [
            (Route::Uart0, &uart[..]),
            (Route::I2c0, &i2c[..]),
            (Route::Spi0, &spi[..]),
            (Route::Spi3, &spi[..]),
            (Route::Jtag, &debug[..]),
            (Route::Pwm2Pa2, &pwm2[..]),
            (Route::Pwm4Pa4, &[1][..]),
            (Route::Pwm5Pa5, &[2][..]),
        ] {
            let pins: Vec<_> = route.pads().iter().map(|pad| pad.number(pkg)).collect();
            assert_eq!(pins, numbers);
        }
    }
}

#[test]
fn gpio_banks_and_pin_numbers_are_independent_of_package_numbers() -> Result<(), Conflict> {
    let mut plan = PinPlan::with_debug_pad_reuse();
    for (pad, bank, pin) in [
        (Pad::Pa0, Port::A, 0),
        (Pad::Pa1, Port::A, 1),
        (Pad::Pa2, Port::A, 2),
        (Pad::Pa4, Port::A, 4),
        (Pad::Pa5, Port::A, 5),
        (Pad::Pb0, Port::B, 0),
        (Pad::Pb1, Port::B, 1),
        (Pad::Pb2, Port::B, 2),
        (Pad::Pb3, Port::B, 3),
        (Pad::Pb4, Port::B, 4),
        (Pad::Pb5, Port::B, 5),
        (Pad::Pb12, Port::B, 12),
        (Pad::Pb13, Port::B, 13),
        (Pad::Pb14, Port::B, 14),
        (Pad::Pb15, Port::B, 15),
        (Pad::Pc0, Port::C, 0),
        (Pad::Pc1, Port::C, 1),
        (Pad::Pc2, Port::C, 2),
        (Pad::Pc3, Port::C, 3),
        (Pad::Pc4, Port::C, 4),
        (Pad::Pa3, Port::A, 3),
        (Pad::Pa6, Port::A, 6),
        (Pad::Pa13, Port::A, 13),
        (Pad::Pa15, Port::A, 15),
        (Pad::Pc5, Port::C, 5),
        (Pad::Pc9, Port::C, 9),
        #[cfg(any(feature = "gpio", feature = "uart2"))]
        (Pad::Pc10, Port::C, 10),
        #[cfg(feature = "gpio")]
        (Pad::Pa9, Port::A, 9),
        #[cfg(feature = "gpio")]
        (Pad::Pd6, Port::D, 6),
        (Pad::Pc12, Port::C, 12),
        (Pad::Pc13, Port::C, 13),
        (Pad::Pc14, Port::C, 14),
        (Pad::Pc15, Port::C, 15),
        (Pad::Pd4, Port::D, 4),
        (Pad::Pd5, Port::D, 5),
    ] {
        assert_eq!(pad.gpio(), (bank, pin));
        assert_eq!(pad.is_jtag(), bank == Port::C && pin < 5);
        plan.reserve_pad(pad)?;
        assert_eq!(plan.reserve_pad(pad), Err(Conflict::Pad(pad)));
    }
    Ok(())
}

#[test]
fn debug_pads_are_protected_before_a_jtag_route_is_requested() -> Result<(), Conflict> {
    let mut plan = PinPlan::default();
    for pad in [Pad::Pc0, Pad::Pc1, Pad::Pc2, Pad::Pc3, Pad::Pc4] {
        assert_eq!(plan.reserve_pad(pad), Err(Conflict::Pad(pad)));
    }
    plan.reserve(Route::Jtag)?;
    assert_eq!(plan.reserve(Route::Jtag), Err(Conflict::Pad(Pad::Pc4)));
    plan.reserve(Route::Uart2)?;
    Ok(())
}

#[test]
fn explicit_debug_reuse_and_full_jtag_are_mutually_exclusive() -> Result<(), Conflict> {
    let mut debug = PinPlan::with_debug_pad_reuse();
    debug.reserve(Route::Jtag)?;
    for &pad in Route::Jtag.pads() {
        assert_eq!(debug.reserve_pad(pad), Err(Conflict::Pad(pad)));
        let mut app = PinPlan::with_debug_pad_reuse();
        app.reserve_pad(pad)?;
        assert_eq!(app.reserve(Route::Jtag), Err(Conflict::Pad(pad)));
        for &other in Route::Jtag.pads() {
            if pad != other {
                app.reserve_pad(other)?;
            }
        }
        assert_eq!(app.reserve_pad(pad), Err(Conflict::Pad(pad)));
    }
    Ok(())
}

#[test]
fn pa2_pwm2_allows_independent_pb2_gpio_and_both_uarts() -> Result<(), Conflict> {
    let mut plan = PinPlan::default();
    plan.reserve(Route::Uart1)?;
    plan.reserve(Route::Uart2)?;
    plan.reserve_pad(Pad::Pb2)?;
    plan.reserve(Route::Pwm2Pa2)?;
    assert_eq!(plan.reserve_pad(Pad::Pa2), Err(Conflict::Pad(Pad::Pa2)));
    assert_eq!(plan.reserve(Route::Spi0), Err(Conflict::Pad(Pad::Pb2)));
    let mut reverse = PinPlan::default();
    reverse.reserve_pad(Pad::Pa2)?;
    assert_eq!(
        reverse.reserve(Route::Pwm2Pa2),
        Err(Conflict::Pad(Pad::Pa2))
    );
    reverse.reserve(Route::Pwm2Pb2)?;
    Ok(())
}

#[test]
fn reject_conflicts_without_leaking_partial_claims() -> Result<(), Conflict> {
    let mut plan = PinPlan::default();
    plan.reserve(Route::Uart0)?;
    plan.reserve(Route::Jtag)?;
    plan.reserve(Route::Pwm1Pb1)?;
    assert_eq!(plan.reserve(Route::I2c0), Err(Conflict::Pad(Pad::Pb1)));
    plan.reserve(Route::Pwm0Pb0)?;
    plan.reserve(Route::Spi0)?;
    assert_eq!(plan.reserve(Route::Spi3), Err(Conflict::Pad(Pad::Pb2)));
    plan.reserve(Route::Pwm4Pa4)?;
    plan.reserve(Route::Pwm5Pa5)?;
    Ok(())
}

#[test]
fn pwm_cannot_be_claimed_twice_on_different_pads() -> Result<(), Conflict> {
    let mut plan = PinPlan::default();
    plan.reserve(Route::Pwm4Pa4)?;
    assert_eq!(plan.reserve(Route::Pwm4Pb4), Err(Conflict::Pwm(4)));
    plan.reserve(Route::Pwm5Pb5)?;
    assert_eq!(plan.reserve(Route::Pwm5Pa5), Err(Conflict::Pwm(5)));
    Ok(())
}

#[test]
fn pwm_conflict_keeps_the_channel_and_releases_the_alternate_pad() -> Result<(), Conflict> {
    for (first, alternate, channel) in [
        (Route::Pwm2Pa2, Route::Pwm2Pb2, 2),
        (Route::Pwm2Pb2, Route::Pwm2Pa2, 2),
        (Route::Pwm4Pa4, Route::Pwm4Pb4, 4),
        (Route::Pwm4Pb4, Route::Pwm4Pa4, 4),
        (Route::Pwm5Pa5, Route::Pwm5Pb5, 5),
        (Route::Pwm5Pb5, Route::Pwm5Pa5, 5),
    ] {
        let mut plan = PinPlan::default();
        plan.reserve(first)?;
        let expected = Err(Conflict::Pwm(channel));
        assert_eq!(plan.reserve(alternate), expected);
        // Retry before touching either pad: a leaked claim would report Pad,
        // and losing the original channel would incorrectly accept this route.
        assert_eq!(plan.reserve(alternate), expected);
        plan.reserve_pad(alternate.pads()[0])?;
    }
    Ok(())
}

#[test]
fn exact_systick_divider_and_24_bit_limit() {
    for mhz in [54, 60, 72, 108, 120, 144] {
        assert_eq!(systick_reload(mhz * 1_000_000, 1000), Some(mhz * 1000 - 1));
    }
    for pair in [(0, 1), (1, 0), (1, 1), (25_000_001, 1000), (0x100_0001, 1)] {
        assert_eq!(systick_reload(pair.0, pair.1), None);
    }
    assert_eq!(systick_reload(0x100_0000, 1), Some(0xff_ffff));
}

#[test]
fn additional_ports_and_shared_gpio() -> Result<(), Conflict> {
    for (route, small, large) in [
        (Route::Uart1, &[20, 21][..], &[24, 25][..]),
        (Route::Uart2, &[37, 35][..], &[50, 48][..]),
        (Route::Spi1, &[37, 38, 36, 35][..], &[50, 51, 49, 48][..]),
        (Route::Spi2, &[27, 28, 29, 30][..], &[31, 32, 33, 34][..]),
    ] {
        for (pkg, expected) in [(Package::Qfn68, small), (Package::Qfn88, large)] {
            assert_eq!(
                route
                    .pads()
                    .iter()
                    .map(|pad| pad.number(pkg))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
    let mut plan = PinPlan::with_debug_pad_reuse();
    plan.reserve(Route::Uart1)?;
    plan.reserve(Route::Uart2)?;
    plan.reserve(Route::Spi2)?;
    assert_eq!(plan.reserve(Route::Spi1), Err(Conflict::Pad(Pad::Pc13)));
    plan.reserve_pad(Pad::Pc1)?;
    assert_eq!(plan.reserve(Route::Jtag), Err(Conflict::Pad(Pad::Pc1)));
    plan.reserve_pad(Pad::Pc4)?;
    Ok(())
}

type RouteCase = (Route, u8, &'static [Pad], Option<u8>);

// Independent review table: signal order, ALT column and shared PWM channel.
const ROUTES: [RouteCase; 18] = [
    (Route::Uart0, 0, &[Pad::Pa0, Pad::Pa1], None),
    (Route::Uart1, 0, &[Pad::Pd4, Pad::Pd5], None),
    (Route::Uart2, 3, &[Pad::Pc13, Pad::Pc15], None),
    (Route::I2c0, 0, &[Pad::Pb0, Pad::Pb1], None),
    (
        Route::Spi0,
        0,
        &[Pad::Pb2, Pad::Pb3, Pad::Pb4, Pad::Pb5],
        None,
    ),
    (
        Route::Spi1,
        0,
        &[Pad::Pc13, Pad::Pc12, Pad::Pc14, Pad::Pc15],
        None,
    ),
    (
        Route::Spi2,
        0,
        &[Pad::Pb12, Pad::Pb13, Pad::Pb14, Pad::Pb15],
        None,
    ),
    (
        Route::Spi3,
        3,
        &[Pad::Pb2, Pad::Pb3, Pad::Pb4, Pad::Pb5],
        None,
    ),
    (
        Route::Jtag,
        0,
        &[Pad::Pc4, Pad::Pc3, Pad::Pc2, Pad::Pc1, Pad::Pc0],
        None,
    ),
    (Route::Pwm0Pb0, 2, &[Pad::Pb0], Some(0)),
    (Route::Pwm1Pb1, 2, &[Pad::Pb1], Some(1)),
    (Route::Pwm2Pb2, 2, &[Pad::Pb2], Some(2)),
    (Route::Pwm2Pa2, 2, &[Pad::Pa2], Some(2)),
    (Route::Pwm3Pb3, 2, &[Pad::Pb3], Some(3)),
    (Route::Pwm4Pb4, 2, &[Pad::Pb4], Some(4)),
    (Route::Pwm5Pb5, 2, &[Pad::Pb5], Some(5)),
    (Route::Pwm4Pa4, 2, &[Pad::Pa4], Some(4)),
    (Route::Pwm5Pa5, 2, &[Pad::Pa5], Some(5)),
];

#[test]
fn every_route_matches_signal_order_and_alt() {
    for (route, alt, pads, _) in ROUTES {
        assert_eq!(route.alt(), alt, "{route:?}");
        assert_eq!(route.pads(), pads, "{route:?}");
    }
}

#[test]
fn ordered_route_pairs_preserve_resources_on_rejection() -> Result<(), Conflict> {
    for (first, _, used, pwm) in ROUTES {
        for (second, _, pads, channel) in ROUTES {
            let mut plan = PinPlan::default();
            plan.reserve(first)?;
            let conflict = pads
                .iter()
                .copied()
                .find(|pad| used.contains(pad))
                .map(Conflict::Pad)
                .or_else(|| channel.filter(|_| channel == pwm).map(Conflict::Pwm));
            assert_eq!(
                plan.reserve(second),
                conflict.map_or(Ok(()), Err),
                "{first:?} then {second:?}"
            );
            if conflict.is_some() {
                for &pad in used {
                    assert_eq!(plan.reserve_pad(pad), Err(Conflict::Pad(pad)));
                }
                for &pad in pads {
                    if !used.contains(&pad) {
                        plan.reserve_pad(pad)?;
                    }
                }
            }
        }
    }
    Ok(())
}
