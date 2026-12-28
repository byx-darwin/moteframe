//! Compile as a downstream crate with the reviewed default features.
#![forbid(unsafe_code)]

use moteframe_ble::{WriteBufferError, WriteSlot};
use moteframe_core::{Dimensions, ReadAt, Rect};
use moteframe_i2c::{BitBangI2c, I2cError, Line};
use moteframe_storage::{RangeError, SliceSource};

struct Pin;
impl Line for Pin {
    fn low(&mut self) {
        panic!()
    }
    fn release(&mut self) {
        panic!()
    }
    fn high(&self) -> bool {
        panic!()
    }
}

struct Panel(Vec<u8>);
impl moteframe_core::DisplayBus for Panel {
    type Error = u8;
    fn command(&mut self, cmd: u8, _: &[u8]) -> Result<(), u8> {
        self.0.push(cmd);
        if cmd == 0 { Err(7) } else { Ok(()) }
    }
    fn pixels(&mut self, _: &[u8]) -> Result<(), u8> {
        panic!("unexpected transfer")
    }
}
struct Clock;
impl moteframe_core::DelayMs for Clock {
    fn delay_ms(&mut self, _: u16) {}
}

fn main() {
    use moteframe_assets::{GeometryError, Raster, Rgb565Be};
    use moteframe_display::{DcsDisplay, Error, InitStep};
    use moteframe_input::{EventQueue, InputError};
    use moteframe_ui::{Axis, LayoutError, Stack};

    let image = Raster::<Rgb565Be>::new(0, 2, 1).unwrap();
    assert_eq!(image.width(), 2);
    assert!(matches!(
        Raster::<Rgb565Be>::new(u32::MAX, 1, 1),
        Err(GeometryError::Overflow)
    ));
    let mut events = EventQueue::<u8, 1>::new();
    events.push(1).unwrap();
    assert_eq!(events.push(2), Err(InputError::Full));
    assert_eq!(events.pop(), Some(1));
    let rect = Rect::new(0, 0, 2, 1);
    let mut slots = Stack::new(rect, Axis::Horizontal, 0).unwrap();
    assert_eq!(slots.take(3), Err(LayoutError::NoSpace));
    assert_eq!(slots.take(2), Ok(rect));
    let mut display = DcsDisplay::new(Panel(Vec::new()), Dimensions::new(2, 1), (0, 0));
    display
        .initialize(&[InitStep::Command(2, &[])], &mut Clock)
        .unwrap();
    assert_eq!(
        display.initialize(&[InitStep::Command(0, &[])], &mut Clock),
        Err(Error::Bus(7))
    );
    assert_eq!(display.suspend(&[], &mut Clock), Err(Error::NotInitialized));
    display
        .initialize(&[InitStep::Command(1, &[])], &mut Clock)
        .unwrap();
    display.suspend(&[], &mut Clock).unwrap();
    assert_eq!(display.into_bus().0, [2, 0, 1]);
    let _: fn(Rect, Dimensions) -> bool = Rect::fits;
    type Bus = BitBangI2c<Pin, Pin, fn()>;
    let init: fn(Pin, Pin, fn(), u16) -> Result<Bus, I2cError> = Bus::new;
    assert!(matches!(
        init(Pin, Pin, || panic!(), 0),
        Err(I2cError::Invalid)
    ));

    let mut slot = WriteSlot::<u8, 1>::new();
    let push: fn(&mut WriteSlot<u8, 1>, u8, &[u8]) -> Result<(), WriteBufferError> =
        WriteSlot::push;
    push(&mut slot, 1, &[7]).unwrap();
    assert_eq!(push(&mut slot, 2, &[8, 9]), Err(WriteBufferError::Full));
    let (meta, payload) = slot.peek().unwrap();
    assert_eq!((meta.target, meta.length), (1, 1));
    assert_eq!(payload, &[7]);

    let mut source = SliceSource::new(&[1]).unwrap();
    let mut out = [99];
    assert!(matches!(
        source.read_exact(u32::MAX, &mut out),
        Err(RangeError::OutOfBounds)
    ));
    assert_eq!(out, [99]);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("{profile} consumer passed");
}
