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

fn main() {
    let _: Option<moteframe_assets::GeometryError> = None;
    let _: Option<moteframe_display::InitStep<'_>> = None;
    let _: Option<moteframe_input::InputError> = None;
    let _: Option<moteframe_ui::Axis> = None;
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
}
