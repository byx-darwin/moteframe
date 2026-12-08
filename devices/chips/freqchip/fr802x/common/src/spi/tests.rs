extern crate std;

use super::{Config, Engine, Error, Mode, Register, Registers};
use core::{
    cell::{Cell, RefCell},
    convert::Infallible,
    num::NonZeroU32,
};
use moteframe_core::{DelayMs, Dimensions, Display, DisplayBus, OutputPin, Rect, SpiWrite};
use moteframe_display::{
    DcsDisplay, GuardedSpiError, GuardedSpiPanelBus, InitStep, Rgb565, SpiError, SpiPanelBus,
};
use std::{collections::VecDeque, rc::Rc, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Select(bool),
    Data(bool),
    Byte(u8),
}

type Trace = Rc<RefCell<Vec<Edge>>>;

#[derive(Default)]
struct Model {
    control: u32,
    control1: u32,
    interrupt_mask: u32,
    sticky_control1: bool,
    sticky_interrupt_mask: bool,
    enabled: Rc<Cell<bool>>,
    divider: u32,
    receive: VecDeque<u8>,
    transmit: VecDeque<u8>,
    max_outstanding: usize,
    cycles: u32,
    tail: u32,
    stalled: bool,
    busy_stuck: bool,
    late_clock: Option<Rc<Cell<u32>>>,
    expire_on_status: Option<(u32, Rc<Cell<u32>>)>,
    overflow: bool,
    writes: Vec<u8>,
    control_writes: Vec<u32>,
    dummy_reads: usize,
    trace: Trace,
}
impl Registers for Model {
    fn read(&mut self, register: Register) -> u32 {
        match register {
            Register::Control => self.control,
            Register::Control1 => self.control1,
            Register::InterruptMask => self.interrupt_mask,
            Register::Divider => self.divider,
            Register::Status => {
                if self.control & (1 << 8) == 0 {
                    return (u32::try_from(self.transmit.len()).unwrap() << 16)
                        | (u32::from(!self.receive.is_empty()) << 3);
                }
                self.cycles += 1;
                if let Some((cycle, clock)) = &self.expire_on_status
                    && self.cycles == *cycle
                {
                    clock.set(clock.get().wrapping_add(2000));
                }
                if !self.stalled && self.cycles.is_multiple_of(3) {
                    if let Some(byte) = self.transmit.pop_front() {
                        self.trace.borrow_mut().push(Edge::Byte(byte));
                        self.receive.push_back(0);
                        self.tail = 2;
                    } else {
                        self.tail = self.tail.saturating_sub(1);
                    }
                }
                if !self.writes.is_empty()
                    && self.transmit.is_empty()
                    && self.tail == 0
                    && let Some(clock) = &self.late_clock
                {
                    clock.set(2000);
                }
                u32::from(
                    !self.transmit.is_empty()
                        || self.tail != 0
                        || (self.busy_stuck && !self.writes.is_empty()),
                ) | (u32::from(self.transmit.is_empty()) << 1)
                    | (u32::from(self.transmit.len() < 16) << 2)
                    | (u32::from(!self.receive.is_empty()) << 3)
            }
            Register::Data if self.control & (1 << 8) == 0 => {
                self.dummy_reads += 1;
                0
            }
            Register::Data => u32::from(self.receive.pop_front().unwrap()),
            Register::RawInterrupt => u32::from(self.overflow),
            _ => 0,
        }
    }

    fn write(&mut self, register: Register, value: u32) {
        match register {
            Register::Control => {
                self.control_writes.push(value);
                self.control = value;
                if value & (1 << 8) != 0 {
                    self.enabled.set(true);
                }
            }
            Register::Control1 if !self.sticky_control1 => self.control1 = value,
            Register::InterruptMask if !self.sticky_interrupt_mask => self.interrupt_mask = value,
            Register::FifoClear => {
                assert_eq!(self.control & (1 << 8), 0);
                assert_eq!(value, 3);
                self.transmit.clear();
                self.receive.clear();
            }
            Register::Divider => self.divider = value,
            Register::Data => {
                let byte = u8::try_from(value).unwrap();
                self.transmit.push_back(byte);
                self.writes.push(byte);
                self.max_outstanding = self
                    .max_outstanding
                    .max(self.transmit.len() + self.receive.len());
                assert!(self.max_outstanding <= 16);
            }
            _ => {}
        }
    }
}

fn nonzero(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).unwrap()
}

fn config() -> Config {
    Config::new(
        Mode::Mode0,
        nonzero(24_000_000),
        nonzero(10_000_000),
        nonzero(2000),
    )
    .unwrap()
}

fn clock(start: u32) -> impl FnMut() -> u32 {
    let mut tick = start;
    move || {
        tick = tick.wrapping_add(1);
        tick
    }
}

#[test]
fn divider_respects_the_board_limit_and_clock_mode() {
    let c = Config::new(
        Mode::Mode3,
        nonzero(24_000_000),
        nonzero(10_000_000),
        nonzero(100),
    )
    .unwrap();
    assert_eq!(c.serial_clock_hz(), 6_000_000);
    assert!(Config::new(Mode::Mode0, nonzero(24_000_000), nonzero(1), nonzero(100)).is_err());
    let engine = Engine::start(Model::default(), clock(0), c).unwrap();
    assert_eq!(engine.io.control_writes, [0, 0xc7, 0x1c7]);
    assert_eq!(engine.io.divider, 1);
    assert_eq!(engine.io.dummy_reads, 1);
}

#[test]
fn claim_rejects_queued_data_while_disabled() {
    let model = Model {
        transmit: VecDeque::from([0xaa]),
        ..Model::default()
    };
    assert!(matches!(
        Engine::start(model, clock(0), config()),
        Err(Error::NotIdle)
    ));
}

#[test]
fn claim_leaves_the_transmitter_disabled_when_polled_mode_is_not_established() {
    for (control1, interrupt_mask) in [(1 << 24, 0), (0, 1 << 3), (1 << 16, 0)] {
        let enabled = Rc::new(Cell::new(false));
        let model = Model {
            control1,
            interrupt_mask,
            sticky_control1: true,
            sticky_interrupt_mask: true,
            enabled: Rc::clone(&enabled),
            ..Model::default()
        };
        assert!(matches!(
            Engine::start(model, clock(0), config()),
            Err(Error::Configuration)
        ));
        assert!(!enabled.get());
    }
}

#[test]
fn claim_ignores_unused_thresholds_and_reserved_bits_in_secondary_readback() {
    let model = Model {
        control1: (1 << 31) | (3 << 8) | 4,
        interrupt_mask: 1 << 31,
        sticky_control1: true,
        sticky_interrupt_mask: true,
        ..Model::default()
    };
    let engine = Engine::start(model, clock(0), config()).unwrap();
    assert!(engine.io.enabled.get());
}

#[test]
fn write_drains_rx_and_waits_for_the_busy_tail_across_timer_wrap() {
    let mut engine = Engine::start(Model::default(), clock(u32::MAX - 35), config()).unwrap();
    let bytes = [0x55; 64];
    engine.write(&bytes).unwrap();
    assert_eq!(engine.io.writes, bytes);
    assert!(engine.io.receive.is_empty());
    assert!(engine.io.transmit.is_empty());
    assert_eq!(engine.io.tail, 0);
    assert!(engine.io.max_outstanding > 1);
}

#[test]
fn a_busy_tail_times_out_and_never_retries_or_accepts_later_bytes() {
    let mut engine = Engine::start(Model::default(), clock(0), config()).unwrap();
    engine.io.busy_stuck = true;
    assert_eq!(engine.write(&[0x2c]), Err(Error::Timeout));
    assert_eq!(engine.io.control, 7);
    assert_eq!(engine.io.dummy_reads, 2);
    assert_eq!(engine.write(&[0xaa]), Err(Error::RecoveryRequired));
    assert_eq!(engine.io.writes, &[0x2c]);
}

#[test]
fn completion_seen_at_the_deadline_is_a_timeout() {
    let time = Rc::new(Cell::new(0));
    let model = Model {
        late_clock: Some(Rc::clone(&time)),
        ..Model::default()
    };
    let mut engine = Engine::start(model, || time.get(), config()).unwrap();
    assert_eq!(engine.write(&[0x2c]), Err(Error::Timeout));
    assert_eq!(engine.write(&[0xff]), Err(Error::RecoveryRequired));
}

#[test]
fn fifo_space_observed_at_the_deadline_cannot_queue_more_panel_bytes() {
    for (start, cycles, expected_queued) in [(0, 2, &[][..]), (u32::MAX - 1_000, 3, &[0x2c][..])] {
        let time = Rc::new(Cell::new(start));
        let trace = Trace::default();
        let spi = Engine::start(
            Model {
                expire_on_status: Some((cycles, Rc::clone(&time))),
                trace: trace.clone(),
                ..Model::default()
            },
            || time.get(),
            config(),
        )
        .unwrap();
        let mut bus = GuardedSpiPanelBus::new(
            spi,
            Pin(trace.clone(), Edge::Select),
            Pin(trace.clone(), Edge::Data),
        );
        // Both bytes belong to the same SPI write in the pixel transfer.
        assert_eq!(
            bus.pixels(&[0x2c, 0x55]),
            Err(GuardedSpiError::Transfer(SpiError::Spi(Error::Timeout)))
        );
        let (mut spi, _, _) = bus.into_parts();
        assert_eq!(spi.io.writes, expected_queued);
        assert_eq!(trace.borrow().last(), Some(&Edge::Select(true)));
        assert!(spi.io.transmit.is_empty());
        assert_eq!(spi.write(&[0xff]), Err(Error::RecoveryRequired));
    }
}

#[test]
fn if_the_timer_freezes_a_stalled_fifo_still_returns() {
    let mut engine = Engine::start(Model::default(), || 73, config()).unwrap();
    engine.io.stalled = true;
    assert_eq!(engine.write(&[0; 64]), Err(Error::Timeout));
    assert_eq!(engine.io.writes.len(), 16);
    assert!(engine.io.transmit.is_empty());
    assert_eq!(engine.io.control, 7);
}

struct Pin(Trace, fn(bool) -> Edge);
impl OutputPin for Pin {
    type Error = Infallible;
    fn set_level(&mut self, high: bool) -> Result<(), Self::Error> {
        self.0.borrow_mut().push(self.1(high));
        Ok(())
    }
}
struct Delay;
impl DelayMs for Delay {
    fn delay_ms(&mut self, _: u16) {}
}

#[test]
fn a_dcs_write_has_the_right_window_colors_and_physical_select_boundaries() {
    let trace = Trace::default();
    let spi = Engine::start(
        Model {
            trace: trace.clone(),
            ..Model::default()
        },
        clock(0),
        config(),
    )
    .unwrap();
    let bus = SpiPanelBus::new(
        spi,
        Pin(trace.clone(), Edge::Select),
        Pin(trace.clone(), Edge::Data),
    );
    let mut display = DcsDisplay::new(bus, Dimensions::new(34, 20), (2, 3));
    display
        .initialize(&[InitStep::Command(0x3a, &[0x55])], &mut Delay)
        .unwrap();
    let rgb = [
        Rgb565::new(31, 0, 0),
        Rgb565::new(0, 63, 0),
        Rgb565::new(0, 0, 31),
    ];
    let pixels: [Rgb565; 33] = core::array::from_fn(|i| rgb[i % 3]);
    display.write(Rect::new(1, 2, 33, 1), &pixels).unwrap();
    let trace = trace.borrow();
    let mut selected = false;
    let mut bytes = Vec::new();
    let mut lengths = Vec::new();
    let mut start = 0;
    for edge in &*trace {
        match *edge {
            Edge::Select(false) => {
                assert!(!selected);
                selected = true;
                start = bytes.len();
            }
            Edge::Select(true) => {
                assert!(selected);
                selected = false;
                lengths.push(bytes.len() - start);
            }
            Edge::Byte(byte) => {
                assert!(selected, "last bit finished after CS was released");
                bytes.push(byte);
            }
            Edge::Data(_) => {}
        }
    }
    assert!(!selected);
    assert_eq!(lengths, [2, 5, 5, 1, 64, 2]);
    assert_eq!(
        &bytes[..13],
        &[0x3a, 0x55, 0x2a, 0, 3, 0, 35, 0x2b, 0, 5, 0, 5, 0x2c]
    );
    assert_eq!(bytes[13..], [0xf8, 0x00, 0x07, 0xe0, 0x00, 0x1f].repeat(11));
}
