// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! DCS stream and transport failure contracts.
use embedded_graphics_core::pixelcolor::raw::RawU16;
use moteframe_core::{Dimensions, Display, DisplayBus, Rect};
use moteframe_display::Rgb565;
use moteframe_display::{DcsDisplay, Error, InitStep, SequenceError, SequenceProgress};

#[derive(Debug, Default)]
struct Bus {
    commands: Vec<(u8, Vec<u8>)>,
    pixels: Vec<u8>,
    fail: bool,
    pixel_fail: bool,
}
impl DisplayBus for Bus {
    type Error = &'static str;
    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), Self::Error> {
        if self.fail {
            return Err("bus");
        }
        self.commands.push((command, data.to_vec()));
        Ok(())
    }
    fn pixels(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        if self.fail || self.pixel_fail {
            return Err("bus");
        }
        assert!(data.len() <= 64);
        self.pixels.extend_from_slice(data);
        Ok(())
    }
}
#[derive(Debug, Default)]
struct Delay(Vec<u16>);
impl moteframe_core::DelayMs for Delay {
    fn delay_ms(&mut self, milliseconds: u16) {
        self.0.push(milliseconds);
    }
}

#[test]
fn test_should_send_inclusive_window_and_big_endian_pixels_in_chunks() {
    let mut display = DcsDisplay::new(Bus::default(), Dimensions::new(240, 240), (0, 0));
    let mut delay = Delay::default();
    assert!(
        display
            .initialize(
                &[InitStep::Command(0x3a, &[0x05]), InitStep::DelayMs(10)],
                &mut delay
            )
            .is_ok()
    );
    assert!(
        display
            .write(
                Rect::new(2, 3, 33, 1),
                &[Rgb565::from(RawU16::new(0xf800)); 33]
            )
            .is_ok()
    );
    let bus = display.into_bus();
    assert_eq!(
        bus.commands,
        vec![
            (0x3a, vec![5]),
            (0x2a, vec![0, 2, 0, 34]),
            (0x2b, vec![0, 3, 0, 3]),
            (0x2c, vec![])
        ]
    );
    assert_eq!(bus.pixels, [0xf8, 0x00].repeat(33));
    assert_eq!(delay.0, vec![10]);
}

#[test]
fn test_should_reject_bad_rectangle_or_length_before_io() {
    let mut display = DcsDisplay::new(Bus::default(), Dimensions::new(240, 240), (0, 0));
    assert!(
        display
            .write(Rect::new(0, 0, 1, 1), &[Rgb565::from(RawU16::new(0))])
            .is_err()
    );
    assert!(display.initialize(&[], &mut Delay::default()).is_ok());
    for rect in [
        Rect::new(239, 0, 2, 1),
        Rect::new(u16::MAX, 0, 2, 1),
        Rect::new(0, 0, 0, 1),
    ] {
        assert!(
            display
                .write(rect, &[Rgb565::from(RawU16::new(0))])
                .is_err()
        );
    }
    assert!(
        display
            .write(Rect::new(0, 0, 2, 1), &[Rgb565::from(RawU16::new(0))])
            .is_err()
    );
    assert_eq!(display.into_bus().commands.len(), 0);
}

#[test]
fn test_should_propagate_bus_failure_and_require_reinitialization() {
    let mut display = DcsDisplay::new(
        Bus {
            fail: true,
            ..Bus::default()
        },
        Dimensions::new(240, 240),
        (0, 0),
    );
    assert!(
        display
            .initialize(&[InitStep::Command(0x11, &[])], &mut Delay::default())
            .is_err()
    );
    assert!(
        display
            .write(Rect::new(0, 0, 1, 1), &[Rgb565::from(RawU16::new(0))])
            .is_err()
    );
}

#[test]
fn test_should_check_physical_offset_overflow() {
    let mut display = DcsDisplay::new(Bus::default(), Dimensions::new(240, 240), (u16::MAX, 0));
    assert!(display.initialize(&[], &mut Delay::default()).is_ok());
    assert!(
        display
            .write(Rect::new(1, 0, 1, 1), &[Rgb565::from(RawU16::new(0))])
            .is_err()
    );
    assert_eq!(display.into_bus().commands.len(), 0);
}

#[test]
fn test_should_allow_last_physical_coordinate_without_intermediate_overflow() {
    let mut display = DcsDisplay::new(Bus::default(), Dimensions::new(1, 1), (u16::MAX, u16::MAX));
    assert!(display.initialize(&[], &mut Delay::default()).is_ok());
    assert!(
        display
            .write(Rect::new(0, 0, 1, 1), &[Rgb565::from(RawU16::new(0))])
            .is_ok()
    );
}

#[test]
fn test_should_invalidate_display_after_pixel_transfer_failure() {
    let mut display = DcsDisplay::new(
        Bus {
            pixel_fail: true,
            ..Bus::default()
        },
        Dimensions::new(1, 1),
        (0, 0),
    );
    assert!(display.initialize(&[], &mut Delay::default()).is_ok());
    assert_eq!(
        display.write(Rect::new(0, 0, 1, 1), &[Rgb565::from(RawU16::new(0))]),
        Err(moteframe_display::Error::Bus("bus"))
    );
    assert_eq!(
        display.write(Rect::new(0, 0, 1, 1), &[Rgb565::from(RawU16::new(0))]),
        Err(moteframe_display::Error::NotInitialized)
    );
    assert_eq!(display.into_bus().commands.len(), 3);
}

#[test]
fn test_should_reuse_unchanged_axes_but_restart_ram_for_every_write() {
    let mut d = DcsDisplay::new(Bus::default(), Dimensions::new(8, 8), (2, 1));
    assert!(d.initialize(&[], &mut Delay::default()).is_ok());
    for (r, p) in [
        (
            Rect::new(0, 0, 2, 1),
            vec![Rgb565::from(RawU16::new(0x1234)); 2],
        ),
        (
            Rect::new(0, 1, 2, 1),
            vec![Rgb565::from(RawU16::new(0x5678)); 2],
        ),
        (
            Rect::new(1, 1, 1, 1),
            vec![Rgb565::from(RawU16::new(0x9abc))],
        ),
        (
            Rect::new(1, 1, 1, 1),
            vec![Rgb565::from(RawU16::new(0xdef0))],
        ),
    ] {
        assert!(d.write(r, &p).is_ok());
    }
    let b = d.into_bus();
    assert_eq!(
        b.commands,
        vec![
            (0x2a, vec![0, 2, 0, 3]),
            (0x2b, vec![0, 1, 0, 1]),
            (0x2c, vec![]),
            (0x2b, vec![0, 2, 0, 2]),
            (0x2c, vec![]),
            (0x2a, vec![0, 3, 0, 3]),
            (0x2c, vec![]),
            (0x2c, vec![])
        ]
    );
    assert_eq!(
        b.pixels,
        vec![
            0x12, 0x34, 0x12, 0x34, 0x56, 0x78, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0
        ]
    );
}
#[derive(Clone, Debug, Default)]
struct SharedBus(std::rc::Rc<std::cell::RefCell<Bus>>);
impl DisplayBus for SharedBus {
    type Error = &'static str;
    fn command(&mut self, c: u8, d: &[u8]) -> Result<(), Self::Error> {
        self.0.borrow_mut().command(c, d)
    }
    fn pixels(&mut self, d: &[u8]) -> Result<(), Self::Error> {
        self.0.borrow_mut().pixels(d)
    }
}
#[test]
fn test_should_forget_cached_axes_after_reinitialization_and_pixel_failure() {
    let bus = SharedBus::default();
    let state = bus.0.clone();
    let mut d = DcsDisplay::new(bus, Dimensions::new(8, 8), (0, 0));
    assert!(d.initialize(&[], &mut Delay::default()).is_ok());
    let r = Rect::new(1, 1, 1, 1);
    assert!(d.write(r, &[Rgb565::from(RawU16::new(1))]).is_ok());
    state.borrow_mut().pixel_fail = true;
    assert_eq!(
        d.write(r, &[Rgb565::from(RawU16::new(2))]),
        Err(moteframe_display::Error::Bus("bus"))
    );
    let n = state.borrow().commands.len();
    assert_eq!(
        d.write(r, &[Rgb565::from(RawU16::new(2))]),
        Err(moteframe_display::Error::NotInitialized)
    );
    assert_eq!(state.borrow().commands.len(), n);
    state.borrow_mut().pixel_fail = false;
    assert!(d.initialize(&[], &mut Delay::default()).is_ok());
    assert!(d.write(r, &[Rgb565::from(RawU16::new(3))]).is_ok());
    assert!(d.initialize(&[], &mut Delay::default()).is_ok());
    assert!(d.write(r, &[Rgb565::from(RawU16::new(4))]).is_ok());
    let cmds: Vec<_> = state.borrow().commands.iter().map(|(c, _)| *c).collect();
    assert_eq!(
        cmds,
        vec![0x2a, 0x2b, 0x2c, 0x2c, 0x2a, 0x2b, 0x2c, 0x2a, 0x2b, 0x2c]
    );
}

#[test]
fn sleep_blocks_writes_until_wake_and_resets_the_window() {
    let bus = SharedBus::default();
    let state = bus.0.clone();
    let mut d = DcsDisplay::new(bus, Dimensions::new(1, 1), (0, 0));
    let mut delay = Delay::default();
    let area = Rect::new(0, 0, 1, 1);
    let red = [Rgb565::from(RawU16::new(0xf800))];
    let blue = [Rgb565::from(RawU16::new(0x001f))];
    let sleep = [InitStep::Command(0x10, &[]), InitStep::DelayMs(5)];

    assert_eq!(
        d.suspend(&sleep, &mut delay),
        Err(moteframe_display::Error::NotInitialized)
    );
    assert!(d.initialize(&[], &mut delay).is_ok());
    assert!(d.write(area, &red).is_ok());
    assert!(d.suspend(&sleep, &mut delay).is_ok());
    assert_eq!(
        d.write(area, &blue),
        Err(moteframe_display::Error::NotInitialized)
    );
    assert_eq!(state.borrow().pixels, [0xf8, 0x00]);
    assert!(
        d.initialize(
            &[InitStep::Command(0x11, &[]), InitStep::DelayMs(8)],
            &mut delay,
        )
        .is_ok()
    );
    assert!(d.write(area, &blue).is_ok());
    let bus = state.borrow();
    let commands: Vec<_> = bus.commands.iter().map(|(command, _)| *command).collect();
    assert_eq!(commands, [0x2a, 0x2b, 0x2c, 0x10, 0x11, 0x2a, 0x2b, 0x2c]);
    assert_eq!(bus.pixels, [0xf8, 0x00, 0x00, 0x1f]);
    assert_eq!(delay.0, [5, 8]);
}

#[test]
fn failed_sleep_prevents_writes_until_initialization_succeeds() {
    let bus = SharedBus::default();
    let state = bus.0.clone();
    let mut d = DcsDisplay::new(bus, Dimensions::new(1, 1), (0, 0));
    let mut delay = Delay::default();
    let area = Rect::new(0, 0, 1, 1);
    let pixel = [Rgb565::from(RawU16::new(0xf800))];
    assert!(d.initialize(&[], &mut delay).is_ok());
    state.borrow_mut().fail = true;
    assert_eq!(
        d.suspend(&[InitStep::Command(0x10, &[])], &mut delay),
        Err(moteframe_display::Error::Bus("bus"))
    );
    state.borrow_mut().fail = false;
    assert_eq!(
        d.write(area, &pixel),
        Err(moteframe_display::Error::NotInitialized)
    );
    assert_eq!(state.borrow().commands, []);
    assert!(
        d.initialize(&[InitStep::Command(0x11, &[])], &mut delay)
            .is_ok()
    );
    assert!(d.write(area, &pixel).is_ok());
}

#[test]
fn stepped_sequence_releases_each_wait_and_defers_unadmitted_commands() {
    use SequenceProgress::{CommandSent, Complete, Deferred, Waiting};

    let bus = SharedBus::default();
    let state = bus.0.clone();
    let mut display = DcsDisplay::new(bus, Dimensions::new(1, 1), (0, 0));
    let steps = [
        InitStep::Command(0x11, &[]),
        InitStep::DelayMs(120),
        InitStep::Command(0x29, &[]),
        InitStep::DelayMs(20),
    ];
    {
        let mut sequence = display.begin_initialize(&steps);
        assert_eq!(sequence.step(900, || false), Ok(Deferred));
        assert_eq!(state.borrow().commands, []);
        assert_eq!(sequence.step(1000, || true), Ok(CommandSent));
        assert_eq!(
            sequence.step(1100, || panic!("settle needs no bus")),
            Ok(Waiting { until_us: 121_100 })
        );
        assert_eq!(
            sequence.step(121_099, || panic!("settle still active")),
            Ok(Waiting { until_us: 121_100 })
        );
        assert_eq!(state.borrow().commands, [(0x11, vec![])]);
        assert_eq!(sequence.step(121_100, || false), Ok(Deferred));
        assert_eq!(sequence.step(122_000, || true), Ok(CommandSent));
        assert_eq!(state.borrow().commands, [(0x11, vec![]), (0x29, vec![])]);
        assert_eq!(
            sequence.step(122_100, || panic!("tail wait needs no bus")),
            Ok(Waiting { until_us: 142_100 })
        );
        assert_eq!(sequence.step(142_100, || false), Ok(Complete));
        assert_eq!(
            sequence.step(142_100, || panic!("complete is inert")),
            Ok(Complete)
        );
    }
    assert!(
        display
            .write(Rect::new(0, 0, 1, 1), &[Rgb565::new(0, 0, 0)])
            .is_ok()
    );
}

#[test]
fn stepped_clock_anomaly_bus_fault_and_cancellation_leave_display_unavailable() {
    let bus = SharedBus::default();
    let state = bus.0.clone();
    let mut display = DcsDisplay::new(bus, Dimensions::new(1, 1), (0, 0));
    let steps = [InitStep::Command(0x11, &[]), InitStep::DelayMs(2)];
    let region = Rect::new(0, 0, 1, 1);
    let color = [Rgb565::new(0, 0, 0)];
    for now in [50, u64::MAX] {
        let mut sequence = display.begin_initialize(&steps);
        assert_eq!(
            sequence.step(now, || true),
            Ok(SequenceProgress::CommandSent)
        );
        if now == 50 {
            assert_eq!(
                sequence.step(50, || false),
                Ok(SequenceProgress::Waiting { until_us: 2050 })
            );
        }
        let invalid_now = if now == 50 { 49 } else { now };
        assert_eq!(
            sequence.step(invalid_now, || false),
            Err(SequenceError::Clock)
        );
        assert_eq!(
            sequence.step(now, || panic!("failed is inert")),
            Err(SequenceError::RecoveryRequired)
        );
    }
    assert_eq!(display.write(region, &color), Err(Error::NotInitialized));
    assert_eq!(state.borrow().commands.len(), 2);

    state.borrow_mut().fail = true;
    {
        let mut sequence = display.begin_initialize(&steps);
        assert_eq!(sequence.step(0, || true), Err(SequenceError::Bus("bus")));
        state.borrow_mut().fail = false;
        assert_eq!(
            sequence.step(1, || true),
            Err(SequenceError::RecoveryRequired)
        );
    }
    assert_eq!(state.borrow().commands.len(), 2);
    assert!(display.initialize(&[], &mut Delay::default()).is_ok());
    {
        let sleep = [InitStep::Command(0x10, &[])];
        let mut sequence = display
            .begin_suspend(&sleep)
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(sequence.step(0, || true), Ok(SequenceProgress::CommandSent));
    }
    assert_eq!(display.write(region, &color), Err(Error::NotInitialized));
}

#[test]
fn reclaiming_an_owned_sequence_preserves_drawing_admission() {
    use SequenceProgress::{CommandSent, Complete};

    let bus = SharedBus::default();
    let trace = bus.0.clone();
    let display = DcsDisplay::new(bus, Dimensions::new(1, 1), (0, 0));
    let area = Rect::new(0, 0, 1, 1);
    let pixels = [Rgb565::new(0, 0, 0)];
    let wake = [InitStep::Command(0x11, &[])];
    let sleep = [InitStep::Command(0x10, &[])];
    let Err((display, Error::NotInitialized)) = display.into_suspend(&sleep) else {
        panic!("sleep on an unavailable display must return the display");
    };
    assert_eq!(trace.borrow().commands, []);

    let mut sequence = display.into_initialize(&wake);
    assert_eq!(sequence.step(0, || true), Ok(CommandSent));
    assert!(!sequence.is_complete());
    let mut display = sequence.into_display();
    assert_eq!(display.write(area, &pixels), Err(Error::NotInitialized));

    let mut sequence = display.into_initialize(&wake);
    assert_eq!(sequence.step(0, || true), Ok(CommandSent));
    assert_eq!(sequence.step(1, || false), Ok(Complete));
    assert!(sequence.is_complete());
    let mut display = sequence.into_display();
    assert!(display.write(area, &pixels).is_ok());

    let Ok(sequence) = display.into_suspend(&sleep) else {
        panic!("initialized display must accept sleep");
    };
    let mut display = sequence.into_display();
    assert_eq!(display.write(area, &pixels), Err(Error::NotInitialized));
    assert!(
        !trace
            .borrow()
            .commands
            .iter()
            .any(|(command, _)| *command == 0x10)
    );
}
