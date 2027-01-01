//! One synthetic PC5 conversion between PB0/PB1 transfer steps. The two
//! handles address disjoint engines and serialize access to shared gates.
use crate::{GATE, SECOND};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};
use mh1902t_chip::{
    Conflict, Pad, PinPlan, Route,
    peripherals::{
        Clocks,
        Port::{B, C},
        Register as R, Registers,
        adc::external::{AcquireError, Channel, External},
        i2c::{
            NormalAddress7,
            step::{Bus, Step},
        },
    },
};

const BASE: u32 = 0x4001_1000;
const STOP: u32 = 1 << 9;
const PC5: u32 = 1 << 10;

// SAFETY: one exported array for the model's static RAM accounting.
#[unsafe(no_mangle)]
static LAYOUT_I2C: [AtomicU32; 41] = [const { AtomicU32::new(0) }; 41];
static CONTROL: AtomicU32 = AtomicU32::new(0);

struct Io;
impl Registers for Io {
    fn read(&mut self, r: R) -> u32 {
        match r {
            R::CoreCount => 25_000,
            R::BusCount => 18_432,
            R::Gate => GATE.load(SeqCst),
            R::Alt(B) | R::Pull(C) => 0,
            R::Data(B) => 3 << 16,
            R::Alt(C) => SECOND.alt.load(SeqCst),
            R::Direction(C) => 1 << 5,
            R::Extra(_) => match r.address() {
                0x4001_1034 => LAYOUT_I2C[4].load(SeqCst) & STOP,
                0x4001_1070 => 6, // idle, TX empty with space
                0x4001_109c => LAYOUT_I2C[0x6c / 4].load(SeqCst),
                a @ BASE..=0x4001_10a0 => LAYOUT_I2C[((a - BASE) / 4) as usize].load(SeqCst),
                0x4001_4000 => CONTROL.load(SeqCst),
                0x4001_4004 => u32::from(CONTROL.load(SeqCst) == 0x5d),
                0x4001_400c => 512,
                0x4001_d810
                | 0x4001_4008
                | 0x4001_4018
                | 0x4000_800b
                | 0x4000_800d..=0x4000_800e => 0,
                _ => panic!(),
            },
            _ => panic!(),
        }
    }

    fn write(&mut self, r: R, value: u32) {
        match r {
            R::Gate => GATE.store(value, SeqCst),
            R::Reset => assert!(value == 1 << 18 || value == 1 << 30),
            R::Alt(C) => SECOND.alt.store(value, SeqCst),
            R::Direction(C) | R::Pull(C) => assert!(value == self.read(r)),
            R::Extra(_) => match r.address() {
                a @ BASE..=0x4001_10a0 => {
                    LAYOUT_I2C[((a - BASE) / 4) as usize].store(value, SeqCst)
                }
                0x4001_4000 => CONTROL.store(value, SeqCst),
                0x4001_4008 | 0x4001_4018 => assert!(value == 0),
                _ => panic!(),
            },
            _ => panic!(),
        }
    }
}

pub(super) fn exercise() {
    let mut plan = PinPlan::default();
    assert!(plan.reserve(Route::Uart1).is_ok() && plan.reserve_uart2_pc10().is_ok());
    let gate = GATE.load(SeqCst);
    let mux = SECOND.alt.fetch_or(PC5, SeqCst) | PC5;
    let mut i2c = Io;
    let Ok(clock) = Clocks::read(&mut i2c) else {
        panic!()
    };
    let Ok(mut bus) = Bus::claim(&mut plan, &mut i2c, clock) else {
        panic!()
    };
    let Ok(mut init) = bus.recover(0, 8) else {
        panic!()
    };
    for now in 0..3 {
        assert!(init.step(now) == Step::Pending);
    }
    assert!(init.step(3) == Step::Done(Ok(())));
    let Ok(address) = NormalAddress7::new(0x42) else {
        panic!()
    };
    let Ok(mut tx) = bus.start(address, &[0x39], &mut [], 4, 8) else {
        panic!()
    };
    assert!(tx.step(4) == Step::Pending && tx.step(5) == Step::Pending);
    assert!(LAYOUT_I2C[4].load(SeqCst) == STOP | 0x39);

    let mut adc = Io;
    assert!(matches!(
        External::acquire(&mut plan, &mut adc, Channel::Pc4),
        Err(AcquireError::Conflict(Conflict::Pad(Pad::Pc4)))
    ));
    let Ok(mut loan) = External::acquire(&mut plan, &mut adc, Channel::Pc5) else {
        panic!()
    };
    assert!(loan.sample(1) == Ok(512) && loan.release().is_ok());
    assert!(plan.reserve_pad(Pad::Pc5).is_ok());
    assert!(SECOND.alt.load(SeqCst) == mux && GATE.load(SeqCst) == gate | (1 << 18));
    assert!(tx.step(6) == Step::Pending && tx.step(7) == Step::Done(Ok(())));
    assert!(bus.ready() && LAYOUT_I2C[0x6c / 4].load(SeqCst) == 0);
    for pad in [Pad::Pb0, Pad::Pb1, Pad::Pc10, Pad::Pc15, Pad::Pd4, Pad::Pd5] {
        assert!(plan.reserve_pad(pad) == Err(Conflict::Pad(pad)));
    }
}
