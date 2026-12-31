//! Peripheral traces, readback faults and uncertain transfer handling.
#![cfg(all(
    feature = "i2c",
    feature = "spi",
    feature = "pwm",
    feature = "watchdog",
    feature = "adc"
))]
use embedded_hal::spi::{Operation, SpiDevice};
use mh1902t_chip::peripherals::{
    self as hw, Clocks, Error, Register, Registers, adc, i2c::I2c, pwm, spi::Spi, watchdog,
};
use moteframe_i2c::{
    NormalAddress7,
    controller::{Controller, ControllerError as IError},
};
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
struct Mock {
    mem: BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    input: BTreeMap<u32, VecDeque<u32>>,
    stuck: Option<u32>,
}
impl Registers for Mock {
    fn read(&mut self, r: Register) -> u32 {
        let a = r.address();
        let access = match a {
            0x4000_800b | 0x4000_800d | 0x4000_800e => hw::Access::TrimByte,
            0x4001_a000 => hw::Access::Halfword,
            _ => hw::Access::Word,
        };
        assert_eq!(r.access(), access);
        if let Some(v) = self.input.get_mut(&a).and_then(VecDeque::pop_front) {
            return v;
        }
        *self.mem.get(&a).unwrap_or(&0)
    }
    fn write(&mut self, r: Register, v: u32) {
        let a = r.address();
        assert_eq!(a % 4, 0);
        assert_ne!(r.access(), hw::Access::TrimByte);
        self.writes.push((a, v));
        if Some(a) == self.stuck {
            return;
        }
        self.mem.insert(a, v);
        match a {
            0x4001_f00c if v == 1 << 18 => {
                self.mem.insert(0x4001_1034, 0);
            }
            0x4001_1010 => {
                if v & 0x200 != 0 {
                    self.mem.insert(0x4001_1034, 0x200);
                }
            }
            0x4001_106c => {
                self.mem.insert(0x4001_109c, v);
            }
            0x4001_d014 => {
                let latch = self.mem.entry(0x4001_d010).or_default();
                *latch = (*latch | (v & 65535)) & !(v >> 16);
                *latch = (*latch & !0x80000) | ((*latch & 8) << 16);
            }
            _ => {}
        }
    }
}
fn setup() -> (Mock, Clocks) {
    let mut io = Mock::default();
    io.mem.extend([
        (0x4001_f02c, 120_000),
        (0x4001_f030, 60_000),
        (0x4001_d010, 0x3_0000),
        (0x4001_1070, 6),
        (0x4001_a028, 6),
    ]);
    let c = hw::initialize(&mut io).unwrap_or_else(|e| panic!("{e:?}"));
    io.writes.clear();
    (io, c)
}
#[test]
fn pwm_does_not_reset_heartbeat() {
    let (mut io, c) = setup();
    assert_eq!(pwm::start(&mut io, c, 1000, 0), Err(Error::InvalidConfig));
    assert_eq!(pwm::start(&mut io, c, 0, 500), Err(Error::InvalidConfig));
    assert_eq!(io.writes, []);
    assert_eq!(pwm::start(&mut io, c, 1000, 250), Ok(()));
    assert_eq!(io.mem[&0x4001_3050], 44_999);
    assert_eq!(io.mem[&0x4001_30c0], 14_999);
    assert_eq!(io.mem[&0x4001_3058], 15);
    io.stuck = Some(0x4001_3058);
    assert_eq!(pwm::stop(&mut io), Err(Error::Readback));
    // Independent pad isolation must succeed even with a stuck timer.
    assert_eq!(hw::gpio_input(&mut io, hw::Port::A, 4, false), Ok(()));
    assert_eq!(io.mem[&0x4001_d180] & 0x30f, 0x100);
    assert_eq!(io.mem[&0x4001_d008] & 16, 16);
    assert_eq!(io.mem[&0x4001_d00c] & 16, 0);
    io.stuck = None;
    let gates = io.mem[&0x4001_f004];
    io.mem.insert(0x4001_f004, gates & !(1 << 21));
    let writes = io.writes.len();
    assert_eq!(pwm::stop(&mut io), Err(Error::Readback));
    assert_eq!(pwm::check_stopped(&mut io), Err(Error::Readback));
    assert_eq!(io.writes.len(), writes);
    io.mem.insert(0x4001_f004, gates);
    assert_eq!(pwm::stop(&mut io), Ok(()));
    assert!(
        !io.writes
            .iter()
            .any(|(a, _)| matches!(a, 0x4001_f00c | 0x4001_3000 | 0x4001_3008))
    );
}
#[test]
fn watchdog_never_reconfigures_running_device() {
    let (mut io, c) = setup();
    assert!(watchdog::start(&mut io, c, u32::MAX).is_err());
    assert!(watchdog::start(&mut io, c, 0).is_err());
    assert_eq!(io.writes, []);
    let dog = watchdog::start(&mut io, c, 3000).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(io.mem[&0x4001_c01c], 180_000_000);
    assert_eq!(dog.feed(&mut io), Ok(()));
    assert_eq!(io.writes.last(), Some(&(0x4001_c00c, 0x76)));
    io.writes.clear();
    let mut armed = false;
    assert!(matches!(
        watchdog::start_tracked(&mut io, c, 30, || armed = true),
        Err(Error::RecoveryRequired)
    ));
    assert!(armed);
    io.mem.insert(0x4001_c000, 3);
    assert!(dog.feed(&mut io).is_err());
    assert_eq!(io.writes, []);
}
#[test]
fn adc_trims_and_stops_on_timeout() {
    let (mut io, _) = setup();
    io.input.insert(0x4001_4004, [0].into());
    io.mem.extend([
        (0x4000_800b, 0x15),
        (0x4000_800d, 0xfe),
        (0x4000_800e, 255),
        (0x4001_4004, 1),
        (0x4001_400c, 0x1042),
    ]);
    assert_eq!(adc::sample_vbat(&mut io, 3), Ok(68));
    assert_eq!(io.mem[&0x4001_4018], 0x15);
    io.mem.insert(0x4001_4004, 0);
    assert_eq!(adc::sample_vbat(&mut io, 3), Err(Error::Timeout));
    assert_eq!(io.mem[&0x4001_4000] & 0x140, 0x100);
    assert!(adc::stopped(&mut io));
    io.mem.insert(0x4001_4000, 0x5e);
    assert!(!adc::stopped(&mut io));
    io.input
        .insert(0x4001_4000, [0, 0x11e, 0x11e, 0x5e, 0x5e, 0x11e].into());
    let mut missed = false;
    assert_eq!(
        adc::sample_vbat_tracked(&mut io, 1, || missed = true),
        Err(Error::Timeout)
    );
    assert!(missed);
    assert!(adc::stopped(&mut io));
    assert!(
        !io.writes
            .iter()
            .any(|(a, _)| (0x4001_d000..0x4001_e000).contains(a))
    );
}

fn addr() -> NormalAddress7 {
    NormalAddress7::new(0x48).unwrap_or_else(|e| panic!("{e:?}"))
}
#[test]
fn i2c_restart_stop_and_lengths() {
    let (mut io, c) = setup();
    io.input.insert(0x4001_1070, [6, 6, 6, 14, 6, 14, 6].into());
    io.input.insert(0x4001_1010, [0x12, 0x34].into());
    let mut bus = I2c::new(&mut io, c, 8).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(bus.write(addr(), &[]), Err(IError::InvalidLength));
    assert_eq!(bus.read(addr(), &mut [0; 256]), Err(IError::InvalidLength));
    assert_eq!(
        bus.write_read(addr(), &[0], &mut []),
        Err(IError::InvalidLength)
    );
    let mut data = [0u8; 2];
    assert_eq!(bus.write_read(addr(), &[7], &mut data), Ok(()));
    assert_eq!(data, [0x12, 0x34]);
    assert_eq!(io.mem[&0x4001_1014], 297);
    assert_eq!(io.mem[&0x4001_1018], 300);
    let cmd: Vec<_> = io
        .writes
        .iter()
        .filter_map(|&(a, v)| (a == 0x4001_1010).then_some(v))
        .collect();
    assert_eq!(cmd, [7, 0x500, 0x300]);
}
#[test]
fn i2c_abort_is_not_success_and_never_retried() {
    for (source, err) in [
        (1, IError::AddressNack),
        (8, IError::DataNack),
        (4096, IError::ArbitrationLost),
    ] {
        let (mut io, c) = setup();
        io.mem.insert(0x4001_1080, source);
        io.input.insert(0x4001_1034, [0, 0, 0, 0, 0x240].into());
        let mut bus = I2c::new(&mut io, c, 5).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(bus.write(addr(), &[1]), Err(err));
        assert_eq!(bus.write(addr(), &[1]), Err(IError::RecoveryRequired));
        assert_eq!(bus.recover(), Ok(()));
        assert_eq!(bus.write(addr(), &[2]), Ok(()));
        assert_eq!(
            io.writes.iter().filter(|(a, _)| *a == 0x4001_1010).count(),
            2
        );
    }
}
#[test]
fn i2c_timeout_requires_released_lines() {
    let (mut io, c) = setup();
    io.mem.insert(0x4001_d010, 0);
    io.mem.insert(0x4001_1070, 0);
    let mut bus = I2c::new(&mut io, c, 3).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(bus.read(addr(), &mut [0]), Err(IError::Timeout));
    assert_eq!(bus.recover(), Err(IError::BusStuck));
    assert_eq!(bus.read(addr(), &mut [0]), Err(IError::RecoveryRequired));
}
#[test]
fn spi_transaction_owns_cs_until_flush() {
    let (mut io, c) = setup();
    io.input.insert(0x4001_a028, [6, 14, 6, 6, 14, 6].into());
    io.input.insert(0x4001_a060, [0, 0x42].into());
    let mut delay = 0;
    let mut dev =
        Spi::new(&mut io, c, 1_000_000, 4, |n| delay += n).unwrap_or_else(|e| panic!("{e:?}"));
    let mut data = [0];
    assert_eq!(
        dev.transaction(&mut [
            Operation::Write(&[0x80]),
            Operation::DelayNs(100),
            Operation::Read(&mut data)
        ]),
        Ok(())
    );
    assert_eq!(delay, 100);
    assert_eq!(data, [0x42]);
    assert_eq!(io.mem[&0x4001_a014], 60);
    // A prior attempt is not a successful disable while ENABLE is set.
    assert_eq!(hw::spi::shutdown(&mut io, true), Err(Error::Readback));
    io.mem.insert(0x4001_d010, 0x80008);
    io.input.insert(0x4001_a008, [2].into());
    assert_eq!(hw::spi::shutdown(&mut io, false), Ok(()));
    assert_eq!(io.mem[&0x4001_a008], 0);
    // PB3 latch is high but the externally sampled pad is still low.
    io.mem.insert(0x4001_d010, 8);
    assert_eq!(hw::spi::shutdown(&mut io, true), Err(Error::Readback));
    io.mem.insert(0x4001_d010, 0x80008);
    io.mem.insert(0x4001_d018, 8);
    assert_eq!(hw::spi::shutdown(&mut io, true), Err(Error::Readback));
    io.mem.insert(0x4001_d018, 0);
    let writes = io.writes.len();
    assert_eq!(hw::spi::shutdown(&mut io, false), Ok(()));
    assert_eq!(io.writes.len(), writes);
    let trace: Vec<_> = io
        .writes
        .into_iter()
        .filter(|(a, _)| matches!(a, 0x4001_a060 | 0x4001_d014))
        .collect();
    assert_eq!(
        trace,
        [
            (0x4001_d014, 8),
            (0x4001_d014, 8 << 16),
            (0x4001_a060, 0x80),
            (0x4001_a060, 0),
            (0x4001_d014, 8)
        ]
    );
}
#[test]
fn spi_stuck_busy_releases_cs_and_poison() {
    let (mut io, c) = setup();
    io.input.insert(0x4001_a028, [6, 14, 7, 7, 7].into());
    io.input
        .insert(0x4001_d010, [8, 0x80008, 0, 0, 8, 8].into());
    let mut dev = Spi::new(&mut io, c, 1_000_000, 3, |_| {}).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(dev.write(&[1]), Err(Error::Timeout));
    assert!(dev.release_failed());
    assert_eq!(dev.write(&[1]), Err(Error::RecoveryRequired));
    assert_eq!(io.mem[&0x4001_d010] & 8, 8);
    io.mem.insert(0x4001_a028, 7);
    assert_eq!(hw::spi::shutdown(&mut io, false), Err(Error::Readback));
    assert_eq!(
        io.writes.iter().filter(|(a, _)| *a == 0x4001_a060).count(),
        1
    );
}

#[test]
fn premature_stop_must_preempt_ready_fifo() {
    // STOP before the read request, coincident with its ready status, or with the first of two bytes.
    for pos in [4, 5, 6, 7] {
        let (mut io, c) = setup();
        let mut flags = VecDeque::from(vec![0; pos]);
        flags.push_back(0x200);
        io.input.insert(0x4001_1034, flags);
        io.input.insert(0x4001_1070, [6, 6, 6, 14, 6, 14, 6].into());
        let mut bus = I2c::new(&mut io, c, 3).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(
            bus.write_read(addr(), &[0], &mut [0; 2]),
            Err(IError::IncompleteRead)
        );
        assert_eq!(bus.write(addr(), &[0]), Err(IError::RecoveryRequired));
        assert_eq!(
            io.writes.iter().filter(|(a, _)| *a == 0x4001_1010).count(),
            if pos < 6 { 1 } else { 2 }
        );
    }
}
#[test]
fn maximum_write_has_one_stop() {
    let (mut io, c) = setup();
    let mut bus = I2c::new(&mut io, c, 1).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(bus.write(addr(), &[0x41; 255]), Ok(()));
    let commands: Vec<_> = io
        .writes
        .iter()
        .filter_map(|&(a, v)| (a == 0x4001_1010).then_some(v))
        .collect();
    assert_eq!(commands.len(), 255);
    assert_eq!(commands.iter().filter(|&&c| c & 0x200 != 0).count(), 1);
    assert_eq!(commands.last(), Some(&0x241));
}
#[test]
fn spi_errors_keep_first_failure_and_poison() {
    let (mut io, clocks) = setup();
    io.input.insert(0x4001_d010, [8, 8].into());
    assert!(matches!(
        Spi::new(&mut io, clocks, 1_000_000, 2, |_| {}),
        Err(Error::Readback)
    ));
    assert!(
        !io.writes
            .iter()
            .any(|(a, _)| matches!(a, 0x4001_a008 | 0x4001_a060))
    );

    for (fault, expected) in [(0x8, Error::Transfer), (0, Error::Readback)] {
        let (mut io, c) = setup();
        io.input
            .insert(0x4001_d010, [8, 0x80008, 0, 0, 8, 0].into());
        io.mem.insert(0x4001_a034, fault);
        io.input.insert(0x4001_a028, [6, 14, 6].into());
        let mut dev =
            Spi::new(&mut io, c, 1_000_000, 2, |_| {}).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(dev.write(&[1]), Err(expected));
        assert!(dev.release_failed());
        assert_eq!(dev.write(&[1]), Err(Error::RecoveryRequired));
        assert_eq!(io.writes.last(), Some(&(0x4001_d014, 8)));
    }
}
#[test]
fn bad_reload_does_not_arm_or_feed() {
    let (mut io, c) = setup();
    io.stuck = Some(0x4001_c01c);
    assert!(matches!(
        watchdog::start(&mut io, c, 3000),
        Err(Error::Readback)
    ));
    assert_eq!(io.writes, [(0x4001_c01c, 180_000_000)]);
    let mut armed = false;
    assert!(watchdog::start_tracked(&mut io, c, 3000, || armed = true).is_err());
    assert!(!armed);
    io.stuck = Some(0x4001_c000);
    assert!(watchdog::start_tracked(&mut io, c, 3000, || armed = true).is_err());
    assert!(armed);
    assert!(io.writes.iter().all(|(addr, _)| *addr != 0x4001_c00c));
}
#[test]
fn adc_saturation_and_fifo_fault() {
    for (raw, offset, flags, result) in [
        (1023, -12i16, 1, Ok(1023)),
        (1, 12, 1, Ok(0)),
        (111, 0, 3, Err(Error::Transfer)),
    ] {
        let (mut io, _) = setup();
        let [lo, hi] = offset.to_le_bytes();
        io.mem.extend([
            (0x4000_800d, u32::from(lo)),
            (0x4000_800e, u32::from(hi)),
            (0x4001_400c, raw),
        ]);
        io.input.insert(0x4001_4004, [0, flags].into());
        assert_eq!(adc::sample_vbat(&mut io, 2), result);
        assert_eq!(io.mem[&0x4001_4000] & 0x140, 0x100);
    }
}

#[test]
fn pwm_one_tick_phases_are_zero_encoded() {
    let (mut io, c) = setup();
    assert_eq!(
        pwm::start(&mut io, c, 30_000_001, 500),
        Err(Error::InvalidConfig)
    );
    assert_eq!(pwm::start(&mut io, c, 30_000_000, 500), Ok(()));
    assert_eq!(io.mem[&0x4001_3050], 0);
    assert_eq!(io.mem[&0x4001_30c0], 0);
}
#[test]
fn tx_error_in_ready_status_is_terminal() {
    let (mut io, c) = setup();
    io.input.insert(0x4001_a028, [6, 0x2e, 6].into());
    let mut dev = Spi::new(&mut io, c, 1_000_000, 3, |_| {}).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(dev.write(&[0]), Err(Error::Transfer));
    assert_eq!(dev.write(&[1]), Err(Error::RecoveryRequired));
    assert_eq!(io.mem[&0x4001_d010] & 8, 8);
}
#[test]
fn nack_wins_over_failed_disable() {
    let (mut io, c) = setup();
    io.input.insert(0x4001_109c, [0, 1, 1, 1].into());
    io.input.insert(0x4001_1034, [0, 0, 0, 0, 0x40].into());
    io.mem.insert(0x4001_1080, 8);
    let mut bus = I2c::new(&mut io, c, 2).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(bus.write(addr(), &[7]), Err(IError::DataNack));
    assert_eq!(bus.write(addr(), &[8]), Err(IError::RecoveryRequired));
    assert!(bus.disable_failed());
    assert_eq!(io.writes.last(), Some(&(0x4001_106c, 0)));
    io.input.insert(0x4001_109c, [1, 0].into());
    assert!(!hw::i2c::disabled(&mut io));
    assert!(hw::i2c::disabled(&mut io));
}

#[test]
fn last_stop_between_status_and_flags_resamples_fifo() {
    let (mut io, c) = setup();
    // Idle and TX ready, then STOP after the first (empty) RX status sample.
    io.input.insert(0x4001_1034, [0, 0, 0, 0, 0, 0x200].into());
    io.input.insert(0x4001_1070, [6, 6, 6, 14, 6].into());
    io.input.insert(0x4001_1010, [0x77].into());
    let mut bus = I2c::new(&mut io, c, 3).unwrap_or_else(|e| panic!("{e:?}"));
    let mut data = [0];
    assert_eq!(bus.read(addr(), &mut data), Ok(()));
    assert_eq!(data, [0x77]);
    assert_eq!(
        io.writes.iter().filter(|(a, _)| *a == 0x4001_1010).count(),
        1
    );
}
