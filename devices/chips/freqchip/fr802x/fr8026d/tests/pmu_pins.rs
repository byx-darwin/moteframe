#![cfg(feature = "pmu-pins")]
use fr8026d_chip::pmu_pins::{Access, DataLatch, Error, Pin, Pins};

struct Model {
    latch: DataLatch,
    r: [u8; 256],
    trace: Vec<(u8, u8)>,
    float: Vec<Pin>,
    fail: Option<u8>,
    output_stuck_low: bool,
}
impl Model {
    fn new() -> Self {
        Self {
            latch: DataLatch::new(Some(0xff)),
            r: [0xa5; 256],
            trace: Vec::new(),
            float: Vec::new(),
            fail: None,
            output_stuck_low: false,
        }
    }
}
impl Access for Model {
    fn latch(&self) -> &DataLatch {
        &self.latch
    }
    fn read(&mut self, reg: u8) -> Option<u8> {
        let value = self.r[usize::from(reg)];
        Some(if reg == 0x31 && self.output_stuck_low {
            value & !0x20
        } else {
            value
        })
    }
    fn write(&mut self, reg: u8, value: u8) -> bool {
        self.trace.push((reg, value));
        if self.fail == Some(reg) {
            return false;
        }
        if reg == 0x36 {
            self.r[0x37] &= !value
        } else {
            self.r[usize::from(reg)] = value
        };
        true
    }
    fn float_alias(&mut self, pin: Pin) -> bool {
        self.float.push(pin);
        true
    }
}
#[test]
fn pp3_alone_keeps_other_pads_clocks_masks_and_pending_flags() {
    let mut model = Model::new();
    let mut pins = Pins::new(&mut model);
    pins.monitor(Pin::Pp3, true).unwrap();
    let bus = pins.into_inner();
    assert!(bus.float.is_empty());
    assert_eq!(bus.r[0x3b] & 127, 0);
    assert_eq!(bus.r[0x3c], 0xa5);
    let mask = 8;
    for (reg, mask, value) in [
        (0x2c, mask, 0),
        (0x2e, mask, mask),
        (0x30, mask, mask),
        (0x32, 0xc0, 0),
        (0x34, mask, mask),
        (0x35, mask, mask),
        (0x49, 0x20, 0x20),
    ] {
        assert_eq!(bus.r[reg], (0xa5 & !mask) | value, "register {reg:x}");
    }
    assert!(
        bus.trace
            .iter()
            .all(|(reg, _)| [0x2c, 0x2e, 0x30, 0x32, 0x34, 0x35, 0x3b, 0x49].contains(reg))
    );
    assert_eq!(bus.r[0x37], 0xa5);
}
#[test]
fn reset_low_latched_before_driver_and_ack_only_observed_owned_pins() {
    let mut model = Model::new();
    model.r[0x30] = 0xff;
    model.r[0x31] = 0xff;
    model.r[0x37] = 0xf8;
    let mut p = Pins::new(&mut model);
    p.output_low(Pin::Pp5).unwrap();
    p.monitor(Pin::Pp4, false).unwrap();
    assert_eq!(p.pending(0x18).unwrap(), 0x18);
    p.acknowledge(0x18).unwrap();
    p.drive(Pin::Pp5, true).unwrap();
    let m = p.into_inner();
    assert_eq!(m.float, [Pin::Pp5, Pin::Pp4]);
    assert_eq!(m.r[0x37], 0xe0);
    let lows = m
        .trace
        .iter()
        .position(|x| x.0 == 0x31 && x.1 & 0x20 == 0)
        .unwrap();
    let drive = m
        .trace
        .iter()
        .position(|x| x.0 == 0x30 && x.1 & 0x20 == 0)
        .unwrap();
    assert!(lows < drive);
    assert_eq!(m.r[0x31], 0xff);
    assert_eq!(m.r[0x35] & 0x10, 0);
    assert_eq!(m.r[0x3c] & 127, 0);
}
#[test]
fn uncertain_output_write_stops_before_enable_and_is_not_retried() {
    let mut m = Model::new();
    m.fail = Some(0x31);
    m.r[0x30] = 0xff;
    m.r[0x31] = 0xff;
    let mut p = Pins::new(&mut m);
    assert_eq!(p.output_low(Pin::Pp5), Err(Error::Write(0x31)));
    let m = p.into_inner();
    assert_eq!(m.r[0x30] & 0x20, 0x20);
    assert_eq!(m.trace.iter().filter(|v| v.0 == 0x31).count(), 1);
}
#[test]
fn output_uses_authoritative_latch_instead_of_sampled_external_pin_levels() {
    let mut model = Model::new();
    model.r[0x31] = 0x10;
    model.r[0x30] = 0xff;
    let mut p = Pins::new(&mut model);
    p.output_low(Pin::Pp5).unwrap();
    // Board output owner supplied 0xff as last commanded latch; external pins actually read 0x10.
    assert_eq!(p.into_inner().r[0x31], 0xdf);
}

#[test]
fn drive_rejects_a_monitored_pad_already_biased_to_the_requested_level() {
    let mut model = Model::new();
    model.output_stuck_low = true;
    let mut pins = Pins::new(&mut model);
    pins.monitor(Pin::Pp5, false).unwrap();

    assert_eq!(pins.drive(Pin::Pp5, false), Err(Error::NotOutput(Pin::Pp5)));
    assert!(pins.into_inner().trace.iter().all(|(reg, _)| *reg != 0x31));
}

#[test]
fn failed_data_write_poisons_shadow_even_when_a_later_caller_retries() {
    let mut m = Model::new();
    let mut pins = Pins::new(&mut m);
    pins.output_low(Pin::Pp5).unwrap();
    let m = pins.into_inner();
    m.trace.clear();
    m.fail = Some(0x31);
    let mut pins = Pins::new(m);
    assert_eq!(pins.drive(Pin::Pp5, true), Err(Error::Write(0x31)));
    assert_eq!(pins.drive(Pin::Pp5, false), Err(Error::UnknownLatch));
    assert_eq!(
        pins.into_inner()
            .trace
            .iter()
            .filter(|w| w.0 == 0x31)
            .count(),
        1
    );
}
#[test]
fn shared_vector_reopens_only_after_all_sources_clear_without_acknowledging_others() {
    use fr8026d_chip::pmu_pins::{SharedVector, finish_dispatch};
    struct N {
        status: [Option<u8>; 2],
        trace: Vec<&'static str>,
    }
    impl SharedVector for N {
        fn clear_cpu_pending(&mut self) {
            self.trace.push("cpu-clear")
        }
        fn status(&mut self, high: bool) -> Option<u8> {
            self.trace.push(if high { "high" } else { "low" });
            self.status[usize::from(high)]
        }
        fn enable(&mut self) {
            self.trace.push("enable")
        }
    }
    let mut n = N {
        status: [Some(2), Some(0x20)],
        trace: vec![],
    };
    assert_eq!(finish_dispatch(&mut n), Ok(0x2002));
    assert_eq!(n.trace, ["cpu-clear", "low", "high"]);
    n.status = [Some(0), None];
    assert_eq!(finish_dispatch(&mut n), Err(Error::Read(0x4d)));
    assert!(!n.trace.contains(&"enable"));
    n.status = [Some(0), Some(0)];
    assert_eq!(finish_dispatch(&mut n), Ok(0));
    assert_eq!(n.trace.last(), Some(&"enable"));
}

#[test]
fn output_readback_failure_invalidates_the_shared_command_shadow() {
    let mut m = Model::new();
    m.output_stuck_low = true;
    let mut pins = Pins::new(&mut m);
    pins.output_low(Pin::Pp5).unwrap();
    assert_eq!(pins.drive(Pin::Pp5, true), Err(Error::Readback(0x31)));
    assert_eq!(pins.drive(Pin::Pp5, false), Err(Error::UnknownLatch));
}

#[test]
fn stale_gpio_flag_from_a_different_shared_cause_cannot_identify_this_irq() {
    use fr8026d_chip::pmu_pins::monitor_source;
    let cause = |low, high, flags| {
        monitor_source(|r| match r {
            0x4c => low,
            0x4d => high,
            0x37 => flags,
            _ => panic!("register"),
        })
    };
    assert_eq!(cause(Some(1), Some(0), Some(0x10)), None);
    assert_eq!(cause(Some(1), Some(0x20), Some(0x10)), None);
    assert_eq!(cause(Some(0), Some(0x20), Some(0x10)), Some(0x10));
    assert_eq!(cause(Some(0), None, Some(0x10)), None);
}

#[test]
fn exclusive_interrupt_acknowledges_only_the_owned_bit_and_rechecks_after_clearing_cpu_pending() {
    use fr8026d_chip::pmu_pins::{MonitorDispatch, acknowledge_only};
    use std::cell::Cell;

    let test = |before: u8, after: u8, shared_after: Option<u8>, write_ok: bool| {
        let cleared_cpu = Cell::new(false);
        let mut writes = vec![];
        let result = acknowledge_only(
            Pin::Pp4,
            |r, v| match (r, v) {
                (0x4c, None) => Some(0),
                (0x4d, None) if cleared_cpu.get() => shared_after,
                (0x4d, None) => Some(0x20),
                (0x37, None) => Some(if cleared_cpu.get() { after } else { before }),
                (0x36, Some(w)) => {
                    writes.push(w);
                    write_ok.then_some(0)
                }
                _ => panic!("unexpected PMU operation"),
            },
            || cleared_cpu.set(true),
        );
        (result, writes, cleared_cpu.get())
    };
    assert_eq!(
        test(0x18, 0, Some(0), true),
        (Ok(MonitorDispatch::Deferred(Some(0x18))), vec![], false)
    );
    assert_eq!(
        test(0x10, 0, Some(0), true),
        (Ok(MonitorDispatch::Handled), vec![0x10], true)
    );
    assert_eq!(
        test(0x10, 8, Some(0), true).0,
        Ok(MonitorDispatch::PendingAfterAck)
    );
    assert_eq!(
        test(0x10, 0, Some(1), true).0,
        Ok(MonitorDispatch::PendingAfterAck)
    );
    assert_eq!(test(0x10, 0, None, true).0, Err(Error::Read(0x4d)));
    assert_eq!(
        test(0x10, 0, Some(0), false),
        (Err(Error::Write(0x36)), vec![0x10], false)
    );
    assert_eq!(
        acknowledge_only(
            Pin::Pp4,
            |_, _| None,
            || panic!("CPU clear before acknowledge")
        ),
        Ok(MonitorDispatch::Deferred(None))
    );
}
