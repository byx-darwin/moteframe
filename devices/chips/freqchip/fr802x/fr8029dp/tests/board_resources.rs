//! Model the declarations used by QFN68 product boards.

use fr8029dp_chip::board_resources::{
    Block, Claim, Conflict, I2c0Pa0Pa1Route, I2c0Pb0Pb1Route, I2c0Route, OutputGpioRoute,
    PROGRAM_UART2, Pad, PinFunction, Pwm4Route, Resource, SWD, Spi0WriteRoute, UnsupportedPad,
    UsbRoute, spi0_write_only, validate,
};

const SPI0: [Resource; 3] = match spi0_write_only(Pad::A(2), Pad::A(4)) {
    Ok(resources) => resources,
    Err(_) => panic!("the SDK SPI0 clock and MOSI route must be available"),
};
const TOUCH_ROUTE: I2c0Pb0Pb1Route = I2c0Pb0Pb1Route;
const TOUCH: [Resource; 3] = TOUCH_ROUTE.resources();
const USB: [Resource; 3] = UsbRoute::Pa0Pa1.resources();
const LCD_CONTROL: [Resource; 4] = [
    Resource::Pad(Pad::A(3)),
    Resource::Pad(Pad::A(5)),
    Resource::Pad(Pad::C(6)),
    Resource::Pad(Pad::C(7)),
];
const BOARD: &[Claim<'_>] = &[
    Claim::new("panel SPI", &SPI0),
    Claim::new("panel control", &LCD_CONTROL),
    Claim::new("touch", &TOUCH),
    Claim::new("USB", &USB),
    Claim::new("SWD", &SWD),
    Claim::new("programming UART", &PROGRAM_UART2),
    Claim::new("BLE wake", &[Resource::Timer(0), Resource::Interrupt(16)]),
];
const _: () = assert!(validate(BOARD).is_ok());

#[test]
fn typed_touch_routes_declare_their_controller_and_pads() {
    const ROUTE_A: I2c0Pa0Pa1Route = I2c0Pa0Pa1Route;
    const ROUTE_B: I2c0Pb0Pb1Route = TOUCH_ROUTE;
    assert_eq!(ROUTE_A.resources(), I2c0Route::Pa0Pa1.resources());
    assert_eq!(ROUTE_B.resources(), I2c0Route::Pb0Pb1.resources());
    assert_eq!(
        validate(&[
            Claim::new("touch", &ROUTE_A.resources()),
            Claim::new("USB", &USB)
        ]),
        Err(Conflict::Overlap {
            resource: Resource::Pad(Pad::A(0)),
            first: "touch",
            second: "USB"
        })
    );
    assert!(
        validate(&[
            Claim::new("touch", &ROUTE_B.resources()),
            Claim::new("USB", &USB)
        ])
        .is_ok()
    );
}

#[test]
fn qfn68_package_numbers_skip_unbonded_port_b_pads() {
    for (pad, pin) in [
        (Pad::A(0), 3),
        (Pad::A(15), 18),
        (Pad::B(0), 19),
        (Pad::B(7), 26),
        (Pad::B(14), 27),
        (Pad::B(15), 28),
        (Pad::C(0), 29),
        (Pad::C(2), 31),
        (Pad::C(3), 32),
        (Pad::C(15), 44),
    ] {
        assert_eq!(pad.package_pin(), Some(pin));
    }
    for pad in [Pad::A(16), Pad::B(8), Pad::B(13), Pad::C(16)] {
        assert_eq!(pad.package_pin(), None);
        let pins = [Resource::Pad(pad)];
        let request = [Claim::new("bad pad", &pins)];
        assert_eq!(
            validate(&request),
            Err(Conflict::Unavailable {
                owner: "bad pad",
                resource: Resource::Pad(pad)
            })
        );
    }
}

#[test]
fn spi0_rejects_wrong_signal_on_bonded_pads() {
    assert_eq!(
        spi0_write_only(Pad::A(0), Pad::A(4)),
        Err(UnsupportedPad {
            function: PinFunction::Spi0Sck,
            pad: Pad::A(0)
        })
    );
    assert_eq!(
        spi0_write_only(Pad::A(2), Pad::B(7)),
        Err(UnsupportedPad {
            function: PinFunction::Spi0Mosi,
            pad: Pad::B(7)
        })
    );
}

#[test]
fn spi_panel_route_keeps_selected_pads_for_board_conflict_check() {
    const ROUTE: Spi0WriteRoute = match Spi0WriteRoute::new(Pad::A(12), Pad::B(6)) {
        Ok(route) => route,
        Err(_) => panic!("valid SPI0 route"),
    };
    assert_eq!(
        ROUTE.resources(),
        [
            Resource::Block(Block::Spi0),
            Resource::Pad(Pad::A(12)),
            Resource::Pad(Pad::B(6)),
        ]
    );
    assert_eq!(
        validate(&[
            Claim::new("panel", &ROUTE.resources()),
            Claim::new("debug", &SWD),
        ]),
        Err(Conflict::Overlap {
            resource: Resource::Pad(Pad::B(6)),
            first: "panel",
            second: "debug",
        })
    );
    assert_eq!(
        Spi0WriteRoute::new(Pad::A(4), Pad::A(2)),
        Err(UnsupportedPad {
            function: PinFunction::Spi0Sck,
            pad: Pad::A(4),
        })
    );
}

#[test]
fn backlight_routes_reserve_both_pwm_and_the_pad() {
    const BACKLIGHT: Pwm4Route = match Pwm4Route::new(Pad::B(4)) {
        Ok(route) => route,
        Err(_) => panic!("valid backlight route"),
    };
    assert_eq!(
        BACKLIGHT.resources(),
        [Resource::Block(Block::Pwm), Resource::Pad(Pad::B(4))]
    );
    let alternate = Pwm4Route::new(Pad::A(4)).unwrap_or_else(|error| panic!("{error:?}"));
    assert!(Pwm4Route::new(Pad::A(1)).is_err());
    assert!(Pwm4Route::new(Pad::B(8)).is_err());
    assert_eq!(
        validate(&[
            Claim::new("external PSRAM", &[Resource::Pad(Pad::C(4))]),
            Claim::new("backlight", &Pwm4Route::Pc4.resources()),
        ]),
        Err(Conflict::Overlap {
            resource: Resource::Pad(Pad::C(4)),
            first: "external PSRAM",
            second: "backlight",
        })
    );
    assert_eq!(
        validate(&[
            Claim::new("panel", &SPI0),
            Claim::new("backlight", &alternate.resources()),
        ]),
        Err(Conflict::Overlap {
            resource: Resource::Pad(Pad::A(4)),
            first: "panel",
            second: "backlight",
        })
    );
    assert_eq!(
        validate(&[
            Claim::new("backlight", &BACKLIGHT.resources()),
            Claim::new("alias", &alternate.resources()),
        ]),
        Err(Conflict::Overlap {
            resource: Resource::Block(Block::Pwm),
            first: "backlight",
            second: "alias",
        })
    );
    assert!(
        validate(&[
            Claim::new("panel", &SPI0),
            Claim::new("backlight", &BACKLIGHT.resources()),
            Claim::new("touch", &TOUCH),
            Claim::new("debug", &SWD),
        ])
        .is_ok()
    );
}

#[test]
fn reports_conflicts_on_i2c_usb_and_debug_pads() {
    let spi_pb0 = spi0_write_only(Pad::B(0), Pad::A(4)).unwrap_or_else(|e| panic!("{e:?}"));
    let spi_pb6 = spi0_write_only(Pad::A(2), Pad::B(6)).unwrap_or_else(|e| panic!("{e:?}"));
    let touch_a = I2c0Route::Pa0Pa1.resources();
    let usb_alt = UsbRoute::Pa2Pa3.resources();
    for (first, second, pad) in [
        (&spi_pb0[..], &TOUCH[..], Pad::B(0)),
        (&spi_pb6[..], &SWD[..], Pad::B(6)),
        (&touch_a[..], &USB[..], Pad::A(0)),
        (&SPI0[..], &usb_alt[..], Pad::A(2)),
    ] {
        let claims = [Claim::new("first", first), Claim::new("second", second)];
        assert_eq!(
            validate(&claims),
            Err(Conflict::Overlap {
                resource: Resource::Pad(pad),
                first: "first",
                second: "second"
            })
        );
    }
}

#[test]
fn distinct_pads_can_still_share_a_controller_and_duplicate_control_pins_fail() {
    let i2c_other = I2c0Route::Pa0Pa1.resources();
    let two_buses = [
        Claim::new("touch", &TOUCH),
        Claim::new("sensor", &i2c_other),
    ];
    assert_eq!(
        validate(&two_buses),
        Err(Conflict::Overlap {
            resource: Resource::Block(Block::I2c0),
            first: "touch",
            second: "sensor",
        })
    );
    let pad = Resource::Pad(Pad::C(7));
    let control_pins = [pad, pad];
    let duplicated_control = [Claim::new("CS and DC", &control_pins)];
    assert_eq!(
        validate(&duplicated_control),
        Err(Conflict::Overlap {
            resource: pad,
            first: "CS and DC",
            second: "CS and DC"
        })
    );
}

#[test]
fn checks_exclusive_timer_dma_and_interrupt_claims() {
    for resource in [
        Resource::Timer(0),
        Resource::DmaChannel(3),
        Resource::Interrupt(9),
    ] {
        let a = [resource];
        let b = [Resource::Pad(Pad::C(6)), resource];
        assert_eq!(
            validate(&[Claim::new("BLE", &a), Claim::new("display", &b)]),
            Err(Conflict::Overlap {
                resource,
                first: "BLE",
                second: "display"
            })
        );
    }
    for resource in [
        Resource::Timer(5),
        Resource::DmaChannel(4),
        Resource::Interrupt(6),
        Resource::Interrupt(42),
        Resource::Interrupt(50),
    ] {
        assert_eq!(
            validate(&[Claim::new("bad resource", &[resource])]),
            Err(Conflict::Unavailable {
                resource,
                owner: "bad resource"
            })
        );
    }
}

#[test]
fn gpio_output_reserves_the_same_bonded_pad_as_peripherals() {
    const CS: OutputGpioRoute = match OutputGpioRoute::new(Pad::A(2)) {
        Ok(route) => route,
        Err(_) => panic!("bonded output pad"),
    };
    for pad in [Pad::A(2), Pad::B(14), Pad::C(15)] {
        let route = OutputGpioRoute::new(pad).unwrap_or_else(|_| panic!("bonded output pad"));
        assert_eq!(route.resources(), [Resource::Pad(pad)]);
    }
    for pad in [Pad::A(16), Pad::B(8), Pad::C(16)] {
        assert_eq!(
            OutputGpioRoute::new(pad),
            Err(UnsupportedPad {
                function: PinFunction::GpioOutput,
                pad
            })
        );
    }
    assert_eq!(
        validate(&[Claim::new("SPI", &SPI0), Claim::new("CS", &CS.resources())]),
        Err(Conflict::Overlap {
            resource: Resource::Pad(Pad::A(2)),
            first: "SPI",
            second: "CS",
        })
    );
}
