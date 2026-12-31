//! Model GPIO output latch independently of the sampled signal.
#![cfg(feature = "gpio")]

use mh1902t_chip::{
    Conflict, Pad, PinPlan, Route,
    peripherals::{
        Error,
        Port::{B, C},
        Register as R, Registers,
        gpio::{Pin, Pull, State},
    },
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Bank {
    words: BTreeMap<u32, u32>,
    writes: Vec<(R, u32)>,
    ignore: Option<usize>,
}

impl Registers for Bank {
    fn read(&mut self, r: R) -> u32 {
        self.words.get(&r.address()).copied().unwrap_or_default()
    }

    fn write(&mut self, r: R, v: u32) {
        self.writes.push((r, v));
        if self.ignore == Some(self.writes.len()) {
            return;
        }
        match r {
            R::SetReset(p) => {
                let d = self.words.entry(R::Data(p).address()).or_default();
                *d = (*d | (v & 0xffff)) & !(v >> 16);
            }
            R::Alt(_) | R::Pull(_) | R::Gate | R::Direction(_) => {
                self.words.insert(r.address(), v);
            }
            #[cfg(feature = "pwm")]
            R::Extra(_) if matches!(r.address(), 0x4001_3028 | 0x4001_3030 | 0x4001_30b8) => {
                self.words.insert(r.address(), v);
            }
            _ => panic!("unexpected write to {r:?}"),
        }
    }
}

fn claim(plan: &mut PinPlan, pad: Pad) -> Pin {
    Pin::claim(plan, pad).unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn pb2_inactive_latch_precedes_drive_and_sample_is_independent() -> Result<(), Error> {
    for high in [false, true] {
        let mut plan = PinPlan::default();
        plan.reserve(Route::Pwm2Pa2)
            .unwrap_or_else(|e| panic!("{e:?}"));
        let mut pin = claim(&mut plan, Pad::Pb2);
        let mut io = Bank::default();
        let before = if high { 0xfffb } else { 0xffff };
        io.words.extend([
            (0x4001_f004, 0x0020_0001),
            (0x4001_d010, before * 0x10001),
            (0x4001_d018, 0xfff3),
            (0x4001_d01c, 0xffff),
            (0x4001_d184, 0xffff_ffff),
        ]);
        assert_eq!(pin.write(&mut io, high), Err(Error::InvalidConfig));
        assert_eq!(pin.read(&mut io), Err(Error::InvalidConfig));
        pin.output(&mut io, high)?;
        assert_eq!(
            io.writes,
            [
                (R::Gate, 0x0030_0001),
                (R::Direction(B), 0xfff7),
                (R::SetReset(B), if high { 4 } else { 4 << 16 }),
                (R::Pull(B), 0xfffb),
                (R::Alt(B), 0xffff_ffdf),
                (R::Direction(B), 0xfff3)
            ]
        );
        assert_eq!(pin.latch(&mut io)?, high);
        assert_eq!(pin.read(&mut io)?, !high);
        pin.write(&mut io, !high)?;
        assert_eq!(io.read(R::Data(B)), before * 0x10001);
        pin.stop(&mut io)?;
        assert_eq!(pin.state(), State::Stopped);
        assert_eq!(io.read(R::Direction(B)), 0xfff7);
        assert_eq!(io.read(R::Pull(B)), 0xfffb);
        assert!(matches!(
            Pin::claim(&mut plan, Pad::Pb2),
            Err(Conflict::Pad(Pad::Pb2))
        ));
        let n = io.writes.len();
        pin.stop(&mut io)?;
        assert_eq!(pin.output(&mut io, high), Err(Error::InvalidConfig));
        assert_eq!(io.writes.len(), n);
    }
    Ok(())
}

#[test]
fn gpio_pull_down_is_not_floating() -> Result<(), Error> {
    let mut pin = claim(&mut PinPlan::default(), Pad::Pb2);
    let mut io = Bank::default();
    assert_eq!(pin.input(&mut io, Pull::Down), Err(Error::InvalidConfig));
    assert_eq!(io.writes, []);
    pin.input(&mut io, Pull::Up)?;
    assert_eq!(io.read(R::Pull(B)), 4);
    let n = io.writes.len();
    assert_eq!(pin.input(&mut io, Pull::Down), Err(Error::InvalidConfig));
    assert_eq!(pin.write(&mut io, false), Err(Error::InvalidConfig));
    assert_eq!(pin.latch(&mut io), Err(Error::InvalidConfig));
    assert_eq!(io.writes.len(), n);
    assert_eq!(pin.state(), State::Input);
    pin.input(&mut io, Pull::Floating)?;
    assert_eq!(io.read(R::Pull(B)), 0);
    assert_eq!(io.read(R::Direction(B)), 4);
    pin.stop(&mut io)
}

#[test]
fn lost_gpio_config_never_enables_an_unverified_output() {
    for lost in 1..=6 {
        let mut io = Bank {
            ignore: Some(lost),
            ..Bank::default()
        };
        io.words.insert(R::Pull(B).address(), 4);
        let mut pin = claim(&mut PinPlan::default(), Pad::Pb2);
        assert_eq!(pin.output(&mut io, true), Err(Error::Readback), "{lost}");
        assert_eq!(pin.state(), State::Fault);
        assert_eq!(pin.write(&mut io, false), Err(Error::RecoveryRequired));
        assert_eq!(pin.output(&mut io, false), Err(Error::RecoveryRequired));
        assert_eq!(io.writes.len(), lost);
        // An ignored high-impedance request leaves the original direction.
        if lost > 2 {
            assert_eq!(io.read(R::Direction(B)), 4);
        }
    }
}

#[test]
fn gpio_fault_allows_only_controlled_shutdown() -> Result<(), Error> {
    let mut io = Bank::default();
    let mut pin = claim(&mut PinPlan::default(), Pad::Pb2);
    pin.output(&mut io, true)?;
    io.ignore = Some(io.writes.len() + 1);
    assert_eq!(pin.write(&mut io, false), Err(Error::Readback));
    assert_eq!(pin.read(&mut io), Err(Error::RecoveryRequired));
    pin.stop(&mut io)?;
    assert_eq!(io.read(R::Direction(B)), 4);
    assert_eq!(pin.state(), State::Stopped);
    for r in [R::Direction(B), R::Alt(B)] {
        let mut pin = claim(&mut PinPlan::default(), Pad::Pb2);
        pin.output(&mut io, false)?;
        io.words.insert(r.address(), 0xffff);
        let before = io.writes.len();
        assert_eq!(pin.write(&mut io, true), Err(Error::Readback));
        assert_eq!(io.writes.len(), before);
        assert_eq!(pin.state(), State::Fault);
        pin.stop(&mut io)?;
    }
    Ok(())
}

#[test]
fn debug_gpio_restores_only_its_saved_pad_after_mode_changes() -> Result<(), Error> {
    for (bit, pad) in [Pad::Pc0, Pad::Pc1, Pad::Pc2, Pad::Pc3, Pad::Pc4]
        .into_iter()
        .enumerate()
    {
        assert!(matches!(Pin::claim(&mut PinPlan::default(),pad),Err(Conflict::Pad(p)) if p==pad));
        let mut io = Bank::default();
        let mut pin = claim(&mut PinPlan::with_debug_pad_reuse(), pad);
        io.words.extend([
            (0x4001_d020, 0x55aa_001f),
            (0x4001_d028, 0x15),
            (0x4001_d02c, 0x1f),
            (0x4001_d188, 0xf000_0000),
        ]);
        pin.input(&mut io, Pull::Floating)?;
        assert_eq!(io.read(R::Alt(C)), 0xf000_0000 | (1 << (bit * 2)));
        pin.output(&mut io, false)?;
        io.words.insert(0x4001_d02c, 0x801f & !(1 << bit));
        pin.stop(&mut io)?;
        assert_eq!(io.read(R::Alt(C)), 0xf000_0000);
        assert_eq!(io.read(R::Data(C)), 0x55aa_001f);
        assert_eq!(io.read(R::Direction(C)), 0x15);
        assert_eq!(io.read(R::Pull(C)), 0x801f);
    }
    Ok(())
}

#[test]
fn debug_gpio_rejects_unknown_mux_and_failed_restoration() -> Result<(), Error> {
    let mut io = Bank::default();
    io.words
        .extend([(R::Gate.address(), 1 << 20), (R::Alt(C).address(), 2)]);
    let mut pin = claim(&mut PinPlan::with_debug_pad_reuse(), Pad::Pc0);
    assert_eq!(pin.output(&mut io, true), Err(Error::InvalidConfig));
    assert_eq!(pin.stop(&mut io), Err(Error::InvalidConfig));
    assert_eq!(pin.state(), State::Reserved);
    assert_eq!(io.read(R::Alt(C)), 2);
    assert_eq!(io.writes, []);
    io.words.insert(R::Alt(C).address(), 0);
    pin.output(&mut io, true)?;
    io.ignore = Some(io.writes.len() + 2);
    assert_eq!(pin.stop(&mut io), Err(Error::Readback));
    assert_eq!(pin.state(), State::RestoreFailed);
    assert_eq!(io.read(R::Direction(C)), 1);
    let writes = io.writes.len();
    assert_eq!(pin.stop(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(io.writes.len(), writes);
    Ok(())
}

#[cfg(feature = "pwm")]
#[test]
fn pa2_duty_and_pb2_gpio_run_with_the_monitor_armed() -> Result<(), Error> {
    use mh1902t_chip::peripherals::{Clocks, pwm::Pwm2};
    let mut io = Bank::default();
    io.words.extend([
        (0x4001_f02c, 120_000),
        (0x4001_f030, 60_000),
        (0x4001_f004, 0x0030_0007),
        (0x4001_3008, 3),
        (0x4001_3000, 6_000_000),
    ]);
    let clocks = Clocks::read(&mut io)?;
    let mut plan = PinPlan::default();
    assert_eq!(plan.reserve(Route::Uart1), Ok(()));
    #[cfg(feature = "uart2")]
    assert_eq!(plan.reserve_uart2_pc10(), Ok(()));
    let mut pb = claim(&mut plan, Pad::Pb2);
    let mut pwm = Pwm2::claim(&mut plan).unwrap_or_else(|e| panic!("{e:?}"));
    pb.output(&mut io, false)?;
    pwm.start(&mut io, clocks, 1000, 250)?;
    pb.write(&mut io, true)?;
    pwm.set_duty(&mut io, 750)?;
    assert_eq!(io.words[&0x4001_30b8], 44_999);
    assert!(pb.latch(&mut io)?);
    pwm.stop(&mut io)?;
    assert_eq!(io.read(R::Alt(B)), 0x10);
    assert_eq!(io.read(R::Direction(B)), 0);
    assert!(pb.latch(&mut io)?);
    pb.stop(&mut io)?;
    assert_eq!(io.read(R::Control), 3);
    assert_eq!(io.read(R::Load), 6_000_000);
    assert_eq!(io.read(R::Gate), 0x0030_0007);
    Ok(())
}

#[test]
fn gpio_clock_loss_prevents_unconfirmed_stop_and_replay() -> Result<(), Error> {
    let mut io = Bank::default();
    let mut pin = claim(&mut PinPlan::default(), Pad::Pb2);
    pin.output(&mut io, false)?;
    io.words.insert(R::Gate.address(), 0);
    let before = io.writes.len();
    assert_eq!(pin.write(&mut io, true), Err(Error::Readback));
    assert_eq!(pin.stop(&mut io), Err(Error::Readback));
    io.words.insert(R::Gate.address(), 1 << 20);
    assert_eq!(pin.stop(&mut io), Err(Error::RecoveryRequired));
    assert_eq!(pin.state(), State::RestoreFailed);
    assert_eq!(io.writes.len(), before);
    Ok(())
}

#[test]
fn restricted_pads_reject_unpowered_or_foreign_functions() -> Result<(), Error> {
    use mh1902t_chip::peripherals::{
        Port::{A, D},
        gpio_input, gpio_output, gpio_read, gpio_write,
    };
    let mut plan = PinPlan::default();
    let mut io = Bank::default();
    assert!(matches!(
        Pin::claim(&mut plan, Pad::Pa9),
        Err(Conflict::Pad(Pad::Pa9))
    ));
    assert_eq!(plan.reserve_pad(Pad::Pa9), Ok(()));
    for pin in 8..=10 {
        assert_eq!(gpio_input(&mut io, A, pin, true), Err(Error::InvalidPin));
        assert_eq!(gpio_output(&mut io, A, pin, true), Err(Error::InvalidPin));
        assert_eq!(gpio_write(&mut io, A, pin, true), Err(Error::InvalidPin));
        assert_eq!(gpio_read(&mut io, A, pin), Err(Error::InvalidPin));
    }
    let mut pin = claim(&mut plan, Pad::Pd6);
    assert_eq!(gpio_output(&mut io, D, 6, false), Err(Error::InvalidPin));
    io.words.insert(R::Gate.address(), 1 << 20);
    for route in [0, 2, 3] {
        io.words.insert(R::Alt(D).address(), route << 12);
        assert_eq!(pin.input(&mut io, Pull::Up), Err(Error::InvalidConfig));
        assert_eq!(pin.output(&mut io, false), Err(Error::InvalidConfig));
    }
    assert_eq!(io.writes, []);
    io.words.insert(R::Alt(D).address(), 0x5555_5555);
    pin.output(&mut io, false)?;
    pin.write(&mut io, true)?;
    assert!(pin.latch(&mut io)?);
    pin.input(&mut io, Pull::Up)?;
    assert_eq!(io.read(R::Alt(D)), 0x5555_5555);
    io.words.insert(R::Alt(D).address(), 2 << 12);
    let n = io.writes.len();
    assert_eq!(pin.stop(&mut io), Err(Error::Readback));
    assert_eq!(io.writes.len(), n);
    Ok(())
}
