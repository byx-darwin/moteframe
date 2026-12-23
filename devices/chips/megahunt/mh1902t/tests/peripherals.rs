//! Host replay of the MH1902T reference wiring and peripheral transactions.
use mh1902t_chip::peripherals::{self as hw, Error, Port, Register as R, Registers};

#[derive(Default)]
struct Fake {
    words: std::collections::BTreeMap<u32, u32>,
    writes: Vec<(u32, u32)>,
    reads: Vec<u32>,
    stuck: Option<u32>,
    stall_after_tx: bool,
}
impl Registers for Fake {
    fn read(&mut self, r: R) -> u32 {
        self.reads.push(r.address());
        if r == R::Eoi && self.stuck != Some(r.address()) {
            self.words.insert(R::Pending.address(), 0);
        }
        self.words.get(&r.address()).copied().unwrap_or_default()
    }
    fn write(&mut self, r: R, value: u32) {
        self.writes.push((r.address(), value));
        if r == R::UartData && self.stall_after_tx {
            self.words.insert(R::Status.address(), 0);
        }
        if self.stuck != Some(r.address()) {
            self.words.insert(r.address(), value);
        }
    }
}
fn fixture(h: u32, p: u32) -> Fake {
    let mut io = Fake::default();
    io.words.extend([
        (0x4001_f02c, h),
        (0x4001_f030, p),
        (0x4001_f004, 0x80),
        (0x4001_d180, u32::MAX),
    ]);
    io
}
#[test]
fn sdk_clock_gates_mux_and_divisor() -> Result<(), Error> {
    let mut io = fixture(120_000, 60_000);
    let clocks = hw::initialize(&mut io)?;
    assert_eq!(clocks.core_hz(), 120_000_000);
    assert_eq!(clocks.reload(), 119_999);
    assert_eq!(io.writes[0], (0x4001_f004, 0x0030_0081));
    assert_eq!(io.writes[1], (0x4001_f00c, 0x0020_0001));
    assert_eq!(io.words[&0x4001_d180], 0xffff_fff0);
    assert!(io.writes.windows(4).any(|w| w
        == [
            (0x4001_600c, 0x80),
            (0x4001_6000, 33),
            (0x4001_6004, 0),
            (0x4001_600c, 3)
        ]));
    assert!(!io.reads.contains(&0x4001_f00c));
    hw::start_timer(&mut io, clocks)?;
    assert_eq!(io.words[&0x4001_3000], 6_000_000);
    assert_eq!(io.words[&0x4001_3008], 3);
    assert!(!hw::ack_timer(&mut io));
    io.words.insert(0x4001_3010, 1);
    assert!(hw::ack_timer(&mut io));
    assert!(!hw::ack_timer(&mut io));
    io.stuck = Some(0x4001_300c);
    io.words.insert(0x4001_3010, 1);
    io.reads.clear();
    assert!(!hw::ack_timer(&mut io));
    assert_eq!(io.reads.iter().filter(|&&r| r == 0x4001_300c).count(), 1);
    Ok(())
}

#[test]
fn bad_clock_never_touches_pins() {
    for (h, p) in [
        (0, 0),
        (60_000, 0),
        (60_000, 60_001),
        (145_000, 30_000),
        (u32::MAX, 1),
        (12_000, 6_000),
    ] {
        let mut io = fixture(h, p);
        assert!(hw::initialize(&mut io).is_err(), "{h}/{p}");
        assert_eq!(io.writes, []);
    }
}
#[test]
fn failed_readback_stops_initialization() {
    for addr in [0x4001_f004, 0x4001_d180, 0x4001_600c, 0x4001_6000] {
        let mut io = fixture(120_000, 60_000);
        io.stuck = Some(addr);
        assert_eq!(hw::initialize(&mut io), Err(Error::Readback));
        assert!(!io.writes.iter().any(|&(a, _)| a == 0x4001_3008));
    }
    let mut io = fixture(120_000, 60_000);
    io.stuck = Some(0x4001_3000);
    let clocks = hw::initialize(&mut io).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(hw::start_timer(&mut io, clocks), Err(Error::Readback));
    assert_eq!(io.words[&0x4001_3008], 0);
}
#[test]
fn bounded_uart_no_implicit_retry() -> Result<(), Error> {
    let mut io = Fake::default();
    assert_eq!(hw::send(&mut io, 42, 3), Err(Error::TxTimeout));
    assert_eq!(io.reads.len(), 3);
    assert_eq!(io.writes, []);
    assert_eq!(hw::receive(&mut io)?, None);
    io.words.insert(0x4001_6014, 0x40);
    hw::send(&mut io, 42, 1)?;
    assert_eq!(io.writes, [(0x4001_6000, 42)]);
    io.stall_after_tx = true;
    io.writes.clear();
    assert_eq!(hw::send(&mut io, 42, 3), Err(Error::TxUncertain));
    assert_eq!(io.writes, [(0x4001_6000, 42)]);
    io.words.insert(0x4001_6014, 1);
    assert_eq!(hw::receive(&mut io)?, Some(42));
    for error in [2, 4, 8, 16, 128] {
        io.words.insert(0x4001_6014, 1 | error);
        assert_eq!(hw::receive(&mut io), Err(Error::RxLine));
    }
    Ok(())
}

#[test]
fn gpio_preserves_neighbors() -> Result<(), Error> {
    let mut io = Fake::default();
    io.words.extend([
        (0x4001_d018, 0xffff),
        (0x4001_d01c, 0xffff),
        (0x4001_d184, u32::MAX),
    ]);
    assert_eq!(
        hw::gpio_output(&mut io, Port::B, 16, false),
        Err(Error::InvalidPin)
    );
    assert_eq!(io.writes, []);
    hw::gpio_output(&mut io, Port::B, 3, false)?;
    assert_eq!(io.words[&0x4001_d014], 8 << 16);
    assert_eq!(io.words[&0x4001_d018], 0xfff7);
    assert_eq!(io.words[&0x4001_d01c], 0xfff7);
    assert_eq!(io.words[&0x4001_d184], u32::MAX ^ (2 << 6));
    hw::gpio_write(&mut io, Port::B, 3, true)?;
    assert_eq!(io.words[&0x4001_d014], 8);
    hw::gpio_input(&mut io, Port::B, 3, true)?;
    assert_eq!(io.words[&0x4001_d018], 0xffff);
    assert_eq!(io.words[&0x4001_d01c], 0xffff);
    io.words.insert(0x4001_d010, 8);
    assert!(!hw::gpio_read(&mut io, Port::B, 3)?);
    io.words.insert(0x4001_d010, 8 << 16);
    assert!(hw::gpio_read(&mut io, Port::B, 3)?);
    Ok(())
}
