// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Offline DCS panel, normalized touch and link scheduling replay.
#![allow(clippy::unwrap_used)]

use core::{
    convert::Infallible,
    num::{NonZeroU32, NonZeroU64},
};
use moteframe_ble::{NotificationBackend, WriteSlot};
use moteframe_core::{DelayMs, DisplayBus, OutputPin, SpiWrite};
use moteframe_device_foundation::{
    Catalog, Demo, Link, Sample, Services, UI_PIXELS, UiMemory, VALUE_BYTES,
    model::{Error, LinkModel, SourceModel},
    scene::SIZE,
    services::{ReceiveError, ServiceReport},
    timing::TimedLink,
};
use moteframe_display::{DcsDisplay, InitStep, SpiPanelBus};
use moteframe_input::{ButtonConfig, InputError, Point, TouchConfig, TouchSample};
use moteframe_ui::{DrawOutcome, RefreshSettings, SessionError};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const WIDTH: usize = 32;
const HEIGHT: usize = 16;
const OFFSET: (u16, u16) = (2, 3);
const LOST_PIXEL: u16 = 0xdead;

struct PanelMemory {
    gram: [[u16; WIDTH]; HEIGHT],
    column: Option<(usize, usize)>,
    row: Option<(usize, usize)>,
    cursor: Option<usize>,
    awake: bool,
    writes: u32,
    pixels_written: usize,
}

impl PanelMemory {
    fn new() -> Self {
        Self {
            gram: [[LOST_PIXEL; WIDTH]; HEIGHT],
            column: None,
            row: None,
            cursor: None,
            awake: false,
            writes: 0,
            pixels_written: 0,
        }
    }
}

struct PanelBus(Rc<RefCell<PanelMemory>>);

fn axis(bytes: &[u8], offset: u16, limit: usize) -> (usize, usize) {
    let [a, b, c, d] = <[u8; 4]>::try_from(bytes).unwrap();
    let first = usize::from(u16::from_be_bytes([a, b]).checked_sub(offset).unwrap());
    let last = usize::from(u16::from_be_bytes([c, d]).checked_sub(offset).unwrap());
    assert!(first <= last && last < limit);
    (first, last)
}

impl DisplayBus for PanelBus {
    type Error = Infallible;

    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), Self::Error> {
        let mut panel = self.0.borrow_mut();
        match command {
            0x10 => {
                assert!(panel.awake);
                panel.awake = false;
                panel.column = None;
                panel.row = None;
                panel.cursor = None;
                panel.gram.fill([LOST_PIXEL; WIDTH]);
            }
            0x11 => {
                assert!(!panel.awake);
                panel.awake = true;
            }
            0x2a => panel.column = Some(axis(data, OFFSET.0, WIDTH)),
            0x2b => panel.row = Some(axis(data, OFFSET.1, HEIGHT)),
            0x2c => panel.cursor = Some(0),
            _ => panic!("unexpected panel model command {command:#04x}"),
        }
        Ok(())
    }

    fn pixels(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut panel = self.0.borrow_mut();
        assert!(panel.awake && bytes.len() <= 64);
        let (left, right) = panel.column.unwrap();
        let (top, bottom) = panel.row.unwrap();
        let width = right - left + 1;
        let mut cursor = panel.cursor.unwrap();
        let (pairs, remainder) = bytes.as_chunks::<2>();
        assert_eq!(remainder, []);
        assert!(cursor + pairs.len() <= width * (bottom - top + 1));
        for &pair in pairs {
            panel.gram[top + cursor / width][left + cursor % width] = u16::from_be_bytes(pair);
            cursor += 1;
        }
        panel.cursor = Some(cursor);
        panel.writes += 1;
        panel.pixels_written += pairs.len();
        Ok(())
    }
}

struct PanelLink {
    radio: LinkModel,
    panel: Rc<RefCell<PanelMemory>>,
    writes_at_accept: u32,
}

impl NotificationBackend for PanelLink {
    type Target = <LinkModel as NotificationBackend>::Target;
    type Error = Error;

    fn notification_capacity(&self, target: Self::Target) -> Result<usize, Error> {
        self.radio.notification_capacity(target)
    }

    fn try_queue_notification(&mut self, target: Self::Target, value: &[u8]) -> Result<(), Error> {
        self.radio.try_queue_notification(target, value)?;
        self.writes_at_accept = self.panel.borrow().writes;
        Ok(())
    }
}

impl Link for PanelLink {
    fn poll(&mut self) -> Result<Option<Self::Target>, Error> {
        self.radio.poll()
    }

    fn receive(
        &mut self,
        slot: &mut WriteSlot<Self::Target, VALUE_BYTES>,
    ) -> Result<(), ReceiveError<Error>> {
        self.radio.receive(slot)
    }

    fn definitely_not_queued(&self, error: &Error) -> bool {
        self.radio.definitely_not_queued(error)
    }
}

struct ServiceDelay<'a>(&'a mut Services<PanelLink>, &'a mut ServiceReport<Error>);

impl DelayMs for ServiceDelay<'_> {
    fn delay_ms(&mut self, milliseconds: u16) {
        for _ in 0..milliseconds {
            self.0.round(self.1);
        }
    }
}

const SLEEP: &[InitStep<'_>] = &[InitStep::Command(0x10, &[]), InitStep::DelayMs(2)];
const WAKE: &[InitStep<'_>] = &[InitStep::Command(0x11, &[]), InitStep::DelayMs(2)];

fn enqueue_touch(demo: &mut Demo<'_, PanelLink>, sample: TouchSample, at_us: u64) {
    demo.services_mut()
        .enqueue_input(Sample::Touch { sample, at_us })
        .unwrap();
}

fn assert_color_strip(panel: &PanelMemory) {
    assert_eq!(
        panel.gram[1][8..16],
        [0xf800, 0x07e0, 0x001f, 0xffff, 0, 0xffe0, 0x07ff, 0xf81f],
    );
}

fn assert_first_wake_frame(panel: &PanelMemory) {
    assert_eq!(panel.gram[2][19..22], [0xffff; 3]);
    assert_eq!(panel.gram[5][19..22], [0xffff, 0, 0]);
    assert_eq!(panel.gram[8][1], 0x001f);
    assert_color_strip(panel);
    assert!(
        panel
            .gram
            .iter()
            .flatten()
            .all(|&pixel| pixel != LOST_PIXEL)
    );
}

fn panel_services(panel: &Rc<RefCell<PanelMemory>>) -> Services<PanelLink> {
    Services::new(
        NonZeroU64::MIN,
        PanelLink {
            radio: LinkModel::new(),
            panel: Rc::clone(panel),
            writes_at_accept: 0,
        },
        ButtonConfig::new(0, Some(100)).unwrap(),
        TouchConfig::new(32, 16, 1, 4, 100).unwrap(),
    )
}

fn wake_panel(
    display: &mut DcsDisplay<PanelBus>,
    demo: &mut Demo<'_, PanelLink>,
) -> ServiceReport<Error> {
    let mut report = ServiceReport::default();
    display
        .initialize(WAKE, &mut ServiceDelay(demo.services_mut(), &mut report))
        .unwrap();
    report
}

#[test]
fn dcs_replays_touch_digits_sleep_and_first_frame_with_link_progress() {
    let catalog = Catalog::new(0).unwrap();
    let mut memory = UiMemory::new(&catalog).unwrap();
    let panel = Rc::new(RefCell::new(PanelMemory::new()));
    let services = panel_services(&panel);
    let mut demo = Demo::new(&mut memory, services, catalog, RefreshSettings::new()).unwrap();
    let mut source = SourceModel::new();
    let mut display = DcsDisplay::new(PanelBus(Rc::clone(&panel)), SIZE, OFFSET);
    assert_eq!(wake_panel(&mut display, &mut demo).rounds, 2);
    assert_eq!(
        demo.step(&mut display, 1, &mut source, 0).draw,
        Ok(DrawOutcome::Drawn)
    );
    assert_color_strip(&panel.borrow());
    assert_eq!(panel.borrow().gram[2][19..22], [0xffff; 3]);
    let cold_pixels = panel.borrow().pixels_written;
    assert_eq!(cold_pixels, WIDTH * HEIGHT);

    let finger = Point { x: 20, y: 4 };
    for (sample, at_us) in [(TouchSample::Down(finger), 1), (TouchSample::Up(finger), 2)] {
        enqueue_touch(&mut demo, sample, at_us);
    }
    for now in 1..4 {
        demo.step(&mut display, 1, &mut source, now);
    }
    assert_eq!(demo.services().snapshot().selection, 1);
    assert_eq!(panel.borrow().gram[2][19..22], [0, 0xffff, 0]);
    assert_eq!(panel.borrow().pixels_written - cold_pixels, 30 * 10);
    enqueue_touch(&mut demo, TouchSample::Down(finger), 4);
    demo.step(&mut display, 1, &mut source, 4);

    let target = demo.services().link().radio.target;
    let writes = panel.borrow().writes;
    let mut sleep_report = ServiceReport::default();
    demo.services_mut()
        .link_mut()
        .radio
        .inject(target, &[0x40])
        .unwrap();
    demo.services_mut().enqueue_notification(&[0x41]).unwrap();
    for (sample, at_us) in [(TouchSample::Cancel, 5), (TouchSample::Up(finger), 6)] {
        enqueue_touch(&mut demo, sample, at_us);
    }
    display
        .suspend(
            SLEEP,
            &mut ServiceDelay(demo.services_mut(), &mut sleep_report),
        )
        .unwrap();
    assert_eq!(
        (
            sleep_report.rounds,
            sleep_report.received,
            sleep_report.accepted
        ),
        (2, 1, 1)
    );
    assert_eq!(sleep_report.input_error, Some(InputError::Sequence));
    assert_eq!(demo.services().snapshot().selection, 1);
    assert!(!panel.borrow().awake);

    for (sample, at_us) in [(TouchSample::Down(finger), 7), (TouchSample::Up(finger), 8)] {
        enqueue_touch(&mut demo, sample, at_us);
    }
    assert!(matches!(
        demo.step(&mut display, 2, &mut source, 8).draw,
        Err(SessionError::NeedsRebind)
    ));
    assert_eq!(demo.services().snapshot().selection, 2);
    assert_eq!(panel.borrow().writes, writes);
    assert_eq!(panel.borrow().gram, [[LOST_PIXEL; WIDTH]; HEIGHT]);

    demo.services_mut()
        .link_mut()
        .radio
        .inject(target, &[0x43])
        .unwrap();
    let wake_report = wake_panel(&mut display, &mut demo);
    assert_eq!((wake_report.rounds, wake_report.received), (2, 1));
    demo.rebind(&mut display, 2).unwrap();
    demo.services_mut().link_mut().radio.blocks = 2;
    demo.services_mut().enqueue_notification(&[0x42]).unwrap();
    let first = demo.step(&mut display, 2, &mut source, 9);
    assert_eq!(first.draw, Ok(DrawOutcome::Drawn));
    assert_eq!((first.services.attempts, first.services.accepted), (3, 1));
    let panel = panel.borrow();
    assert_eq!(first.services.polls, 2 + panel.writes - writes);
    let writes_at_accept = demo.services().link().writes_at_accept;
    assert!(writes < writes_at_accept && writes_at_accept < panel.writes);
    assert_first_wake_frame(&panel);
    assert!(demo.services().snapshot().connected);
    assert!(
        demo.pending().is_some(),
        "the link marker changed during the first frame"
    );
}

#[test]
fn service_timing_includes_run_edges_and_latches_clock_regression() {
    let now = Cell::new(100);
    let mut link = TimedLink::new(LinkModel::new(), || now.get(), NonZeroU32::new(20).unwrap());
    assert!(!link.timing().within_budget());
    let mut frozen = TimedLink::new(LinkModel::new(), || 100, NonZeroU32::new(20).unwrap());
    assert!(frozen.poll().unwrap().is_some());
    assert!(!frozen.timing().within_budget());
    link.inner_mut().poll_faults = 1;

    now.set(120);
    assert_eq!(link.poll(), Err(Error::Poll));
    let boundary = link.timing();
    assert_eq!(boundary.polls, 1);
    assert_eq!(boundary.max_gap_us, 20);
    assert!(boundary.within_budget());

    now.set(141);
    let overdue = link.timing();
    assert_eq!(overdue.max_gap_us, 21);
    assert!(!overdue.within_budget());
    assert_eq!(link.timing().polls, 1);
    assert_eq!(link.poll(), Ok(Some(link.inner().target)));
    assert_eq!(link.timing().polls, 2);

    now.set(140);
    assert!(link.timing().clock_regressed);
    now.set(142);
    assert!(link.poll().unwrap().is_some());
    assert!(!link.timing().within_budget());
}

/// Synchronous 8 MHz wire model with 1 us per control-pin operation.
struct PanelWire<'a> {
    panel: PanelBus,
    clock: &'a Cell<u64>,
    selected: bool,
    data: bool,
    command: Option<u8>,
}

struct PanelSpi<'a>(Rc<RefCell<PanelWire<'a>>>);

impl SpiWrite for PanelSpi<'_> {
    type Error = Infallible;

    fn write(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let mut wire = self.0.borrow_mut();
        assert!(wire.selected);
        wire.clock
            .set(wire.clock.get() + u64::try_from(data.len()).unwrap());
        if wire.data {
            if let Some(command) = wire.command.take() {
                wire.panel.command(command, data)
            } else {
                wire.panel.pixels(data)
            }
        } else {
            let [command] = data else {
                panic!("expected one DCS opcode")
            };
            assert!(wire.command.is_none());
            if matches!(command, 0x2a | 0x2b) {
                wire.command = Some(*command);
                Ok(())
            } else {
                wire.panel.command(*command, &[])
            }
        }
    }
}

struct WirePin<'a> {
    wire: Rc<RefCell<PanelWire<'a>>>,
    chip_select: bool,
}

impl OutputPin for WirePin<'_> {
    type Error = Infallible;

    fn set_level(&mut self, high: bool) -> Result<(), Self::Error> {
        let mut wire = self.wire.borrow_mut();
        wire.clock.set(wire.clock.get() + 1);
        if self.chip_select {
            wire.selected = !high;
            assert!(!high || wire.command.is_none());
        } else {
            wire.data = high;
        }
        Ok(())
    }
}

struct TimedDelay<'a, B: Link> {
    clock: &'a Cell<u64>,
    services: &'a mut Services<B>,
    report: &'a mut ServiceReport<B::Error>,
}

impl<B: Link> DelayMs for TimedDelay<'_, B> {
    fn delay_ms(&mut self, millis: u16) {
        for _ in 0..u32::from(millis) * 10 {
            self.clock.set(self.clock.get() + 100);
            self.services.round(self.report);
        }
    }
}

#[test]
fn spi_frame_and_panel_waits_report_service_gaps() {
    let now = Cell::new(0);
    let panel = Rc::new(RefCell::new(PanelMemory::new()));
    let wire = Rc::new(RefCell::new(PanelWire {
        panel: PanelBus(Rc::clone(&panel)),
        clock: &now,
        selected: false,
        data: false,
        command: None,
    }));
    let mut display = DcsDisplay::new(
        SpiPanelBus::new(
            PanelSpi(Rc::clone(&wire)),
            WirePin {
                wire: Rc::clone(&wire),
                chip_select: true,
            },
            WirePin {
                wire: Rc::clone(&wire),
                chip_select: false,
            },
        ),
        SIZE,
        OFFSET,
    );
    let catalog = Catalog::new(0).unwrap();
    let mut memory = UiMemory::new(&catalog).unwrap();
    let link = TimedLink::new(
        LinkModel::new(),
        || now.get(),
        NonZeroU32::new(104).unwrap(),
    );
    let services = Services::new(
        NonZeroU64::MIN,
        link,
        ButtonConfig::new(0, Some(100)).unwrap(),
        TouchConfig::new(32, 16, 1, 4, 100).unwrap(),
    );
    let mut demo = Demo::new(&mut memory, services, catalog, RefreshSettings::new()).unwrap();
    let mut source = SourceModel::new();
    let mut report = ServiceReport::default();
    display
        .initialize(
            &WAKE[..1],
            &mut TimedDelay {
                clock: &now,
                services: demo.services_mut(),
                report: &mut report,
            },
        )
        .unwrap();
    assert_eq!(
        demo.step(&mut display, 1, &mut source, now.get()).draw,
        Ok(DrawOutcome::Drawn)
    );
    let frame = demo.services_mut().link_mut().timing();
    assert_eq!(frame.max_gap_us, 25 + 2 * u64::try_from(UI_PIXELS).unwrap());
    assert!(frame.within_budget());
    assert_color_strip(&panel.borrow());

    let mut delay = TimedDelay {
        clock: &now,
        services: demo.services_mut(),
        report: &mut report,
    };
    display.suspend(SLEEP, &mut delay).unwrap();
    display.initialize(WAKE, &mut delay).unwrap();
    assert_eq!(report.polls, 40);
    demo.rebind(&mut display, 2).unwrap();
    let target = demo.services().link().inner().target;
    demo.services_mut()
        .link_mut()
        .inner_mut()
        .inject(target, &[0x31])
        .unwrap();
    demo.services_mut().enqueue_notification(&[0x32]).unwrap();
    let after_wake = demo.step(&mut display, 2, &mut source, now.get());
    assert_eq!(after_wake.draw, Ok(DrawOutcome::Drawn));
    assert_eq!(
        (after_wake.services.received, after_wake.services.accepted),
        (1, 1)
    );
    assert_color_strip(&panel.borrow());
    let timed = demo.services_mut().link_mut().timing();
    assert_eq!(timed.max_gap_us, 104);
    assert!(timed.within_budget());

    now.set(now.get() + 105);
    let missed = demo.services_mut().link_mut().timing();
    assert_eq!(missed.max_gap_us, 105);
    assert!(!missed.within_budget());
}
