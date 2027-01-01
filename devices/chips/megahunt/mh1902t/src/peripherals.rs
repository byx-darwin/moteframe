//! MH1902T APB transactions. The firmware owns MMIO and interrupt exclusion.
//! Clock counts come from SYSCTRL after ROM handoff. Never retune a live PLL.
use crate::systick_reload;

#[cfg(feature = "adc")]
pub mod adc;
#[cfg(feature = "edges")]
pub mod edges;
#[cfg(feature = "gpio")]
pub mod gpio;
#[cfg(feature = "i2c")]
pub mod i2c;
#[cfg(feature = "pwm")]
pub mod pwm;
#[cfg(feature = "qspi-read")]
pub mod qspi;
#[cfg(feature = "spi")]
pub mod spi;
#[cfg(any(feature = "uart1", feature = "uart2"))]
pub mod uart;
#[cfg(feature = "uart1")]
pub mod uart1;
#[cfg(feature = "uart2")]
pub mod uart2;
#[cfg(feature = "watchdog")]
pub mod watchdog;

/// Only this module can construct optional peripheral addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peripheral(u32);

#[cfg(any(
    feature = "edges",
    feature = "i2c",
    feature = "spi",
    feature = "pwm",
    feature = "adc",
    feature = "watchdog",
    feature = "uart1",
    feature = "uart2"
))]
const fn reg(address: u32) -> Register {
    Register::Extra(Peripheral(address))
}

/// GPIO register banks, independent of bonding and board routing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Port {
    /// PA.
    A,
    /// PB.
    B,
    /// PC.
    C,
    /// PD.
    D,
}

/// The closed set of registers used by the reference profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register {
    /// An address from an enabled driver. Use `Self::access` for transfer width.
    #[cfg(any(
        feature = "edges",
        feature = "i2c",
        feature = "spi",
        feature = "pwm",
        feature = "watchdog",
        feature = "adc",
        feature = "uart1",
        feature = "uart2"
    ))]
    Extra(Peripheral),
    /// HCLK cycles per millisecond.
    CoreCount,
    /// PCLK cycles per millisecond.
    BusCount,
    /// APB clock gates.
    Gate,
    /// APB reset pulses, write only.
    Reset,
    /// Two bits per pin.
    Alt(Port),
    /// GPIO data.
    Data(Port),
    /// Atomic set/reset.
    SetReset(Port),
    /// Active-low output enable.
    Direction(Port),
    /// Pull-up enable.
    Pull(Port),
    /// UART0 data or DLL when DLAB is set.
    UartData,
    /// UART0 IER or DLH when DLAB is set.
    UartHigh,
    /// UART0 line control.
    Line,
    /// UART0 line status.
    Status,
    /// TIMM0 channel 0 period.
    Load,
    /// TIMM0 channel 0 control.
    Control,
    /// Read to acknowledge TIMM0 channel 0.
    Eoi,
    /// Masked interrupt status.
    Pending,
}

/// Width of an individual bus operation, independent of the Rust value type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read-only factory calibration byte. Never issue wider accesses here.
    TrimByte,
    /// A 16-bit register adjacent to reserved bits.
    Halfword,
    /// A naturally aligned 32-bit register.
    Word,
}

impl Register {
    /// Required access width. Direction and side effects are register-specific.
    #[must_use]
    #[inline]
    pub const fn access(self) -> Access {
        #[cfg(feature = "adc")]
        if let Self::Extra(Peripheral(0x4000_800b | 0x4000_800d | 0x4000_800e)) = self {
            return Access::TrimByte;
        }
        #[cfg(feature = "spi")]
        if let Self::Extra(Peripheral(0x4001_a000)) = self {
            return Access::Halfword;
        }
        Access::Word
    }

    /// MH1902T address, including byte-wide trim and halfword SPI control. Never use this map on the MPS2 board.
    #[must_use]
    #[cfg_attr(
        any(
            feature = "edges",
            feature = "i2c",
            feature = "spi",
            feature = "pwm",
            feature = "watchdog",
            feature = "adc",
            feature = "uart1",
            feature = "uart2"
        ),
        allow(
            clippy::inline_always,
            reason = "fold constant MMIO addresses at the call site instead of dispatching every register access"
        ),
        inline(always)
    )]
    pub const fn address(self) -> u32 {
        match self {
            #[cfg(any(
                feature = "edges",
                feature = "i2c",
                feature = "spi",
                feature = "pwm",
                feature = "watchdog",
                feature = "adc",
                feature = "uart1",
                feature = "uart2"
            ))]
            Self::Extra(p) => p.0,
            Self::CoreCount => 0x4001_f02c,
            Self::BusCount => 0x4001_f030,
            Self::Gate => 0x4001_f004,
            Self::Reset => 0x4001_f00c,
            Self::Alt(p) => 0x4001_d180 + 4 * p as u32,
            Self::Data(p) => 0x4001_d000 + 16 * p as u32,
            Self::SetReset(p) => 0x4001_d004 + 16 * p as u32,
            Self::Direction(p) => 0x4001_d008 + 16 * p as u32,
            Self::Pull(p) => 0x4001_d00c + 16 * p as u32,
            Self::UartData => 0x4001_6000,
            Self::UartHigh => 0x4001_6004,
            Self::Line => 0x4001_600c,
            Self::Status => 0x4001_6014,
            Self::Load => 0x4001_3000,
            Self::Control => 0x4001_3008,
            Self::Eoi => 0x4001_300c,
            Self::Pending => 0x4001_3010,
        }
    }
}

/// Peripheral backend. Read-modify-write operations require exclusive ownership.
pub trait Registers {
    /// Perform one read at `Register::access` width, zero-extended to u32.
    fn read(&mut self, register: Register) -> u32;
    /// Write once at `Register::access` width. Never write to a trim byte.
    fn write(&mut self, register: Register, value: u32);
    /// SPI/PWM output switch. An interrupt-aware backend can publish the
    /// intended state before the write, even when the call never returns.
    /// Inspect enable bit 0. A masked, stopped PWM2 has a nonzero control word.
    #[cfg(any(feature = "spi", feature = "pwm"))]
    fn write_output(&mut self, register: Register, value: u32) {
        self.write(register, value);
    }
}

/// Failures are terminal for the current transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Inconsistent or unsupported ROM clock counters.
    Clock,
    /// UART divider cannot achieve 115200 within 3%.
    Baud,
    /// Peripheral register did not retain its configuration.
    Readback,
    /// GPIO number outside the bank or a protected pad.
    InvalidPin,
    /// Transmitter never became idle. No byte written.
    TxTimeout,
    /// Byte submitted, completion unknown. Do not retry automatically.
    TxUncertain,
    /// Receiver signalled a line or FIFO error.
    RxLine,
    /// Unsupported period, divisor or poll budget.
    InvalidConfig,
    /// Bounded wait expired. A write may already have taken effect.
    Timeout,
    /// Hardware reported a transfer fault.
    Transfer,
    /// Reinitialization is required before another transfer.
    RecoveryRequired,
}

/// Validated clock-derived values for the current boot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clocks {
    core: u32,
    bus_ms: u32,
    reload: u32,
}
impl Clocks {
    /// Snapshot the current ROM clock counters without changing any peripheral.
    /// # Errors
    /// Reject zero, unstable or unsupported clock rates.
    #[inline]
    pub fn read(io: &mut impl Registers) -> Result<Self, Error> {
        let h = io.read(R::CoreCount);
        let p = io.read(R::BusCount);
        if !(1..=144_000).contains(&h)
            || p == 0
            || p > h
            || io.read(R::CoreCount) != h
            || io.read(R::BusCount) != p
        {
            return Err(Error::Clock);
        }
        let core = h * 1000;
        let reload = systick_reload(core, 1000).ok_or(Error::Clock)?;
        Ok(Self {
            core,
            bus_ms: p,
            reload,
        })
    }

    /// Effective core frequency in Hz.
    #[must_use]
    pub const fn core_hz(self) -> u32 {
        self.core
    }
    /// `SysTick` LOAD for a 1 kHz tick.
    #[must_use]
    pub const fn reload(self) -> u32 {
        self.reload
    }
}

use Register as R;

fn update(io: &mut impl Registers, r: R, mask: u32, bits: u32) -> Result<(), Error> {
    let value = (io.read(r) & !mask) | bits;
    io.write(r, value);
    if io.read(r) & mask != bits {
        return Err(Error::Readback);
    }
    Ok(())
}

/// Start GPIO, UART0 on PA0/PA1 (115200 8N1) and TIMM0 with interrupts masked.
/// Caller owns those pins and the entire timer block during its reset.
/// # Errors
/// Reject unusable clock counters before touching gates and stop on readback failure.
pub fn initialize(io: &mut impl Registers) -> Result<Clocks, Error> {
    const GATES: u32 = (1 << 21) | (1 << 20) | 1;
    let clocks = Clocks::read(io)?;
    let bus = clocks.bus_ms * 1000;
    let divisor = (bus / 16 + 57_600) / 115_200;
    let nominal = 16 * 115_200 * divisor;
    if divisor == 0 || bus.abs_diff(nominal) > nominal / 100 * 3 {
        return Err(Error::Baud);
    }
    update(io, R::Gate, GATES, GATES)?;
    // Leave GPIO and unrelated APB peripherals out of the write-only reset.
    io.write(R::Reset, (1 << 21) | 1);
    // Match the SDK polling path: establish the UART pins before selecting DLL/DLH.
    update(io, R::Alt(Port::A), 0xf, 0)?;
    io.write(R::Line, 0x80);
    if io.read(R::Line) & 0x80 == 0 {
        return Err(Error::Readback);
    }
    io.write(R::UartData, divisor & 255);
    io.write(R::UartHigh, divisor >> 8);
    let ok =
        io.read(R::UartData) & 255 == divisor & 255 && io.read(R::UartHigh) & 255 == divisor >> 8;
    // Leave the divisor bank even when verification failed. Never submit
    // a byte to offset zero until DLAB is known to be clear.
    io.write(R::Line, 0);
    if !ok || io.read(R::Line) & 0x80 != 0 {
        return Err(Error::Readback);
    }
    io.write(R::Line, 3);
    if io.read(R::Line) & 255 != 3 {
        return Err(Error::Readback);
    }
    Ok(clocks)
}

/// Poll TEMT at most `budget` times per phase. Never retry after submitting a byte.
/// # Errors
/// Distinguishes a busy transmitter before submission from an uncertain completion.
pub fn send(io: &mut impl Registers, byte: u8, budget: u32) -> Result<(), Error> {
    if !(0..budget).any(|_| io.read(R::Status) & 0x40 != 0) {
        return Err(Error::TxTimeout);
    }
    io.write(R::UartData, u32::from(byte));
    if !(0..budget).any(|_| io.read(R::Status) & 0x40 != 0) {
        return Err(Error::TxUncertain);
    }
    Ok(())
}

const RX_ERRORS: u32 = 0x9e;

/// Sample UART0 at startup before TX polling can clear line status.
/// Return the observed LSR error bits. Discard at most one suspect byte,
/// only if DR is set. A clean pending byte stays available to [`receive`].
/// For use by the exclusive boot probe with DLAB clear, never a stream reset.
#[must_use]
pub fn discard_startup_rx_error(io: &mut impl Registers) -> u32 {
    let status = io.read(R::Status);
    let errors = status & RX_ERRORS;
    if errors != 0 && status & 1 != 0 {
        io.read(R::UartData);
    }
    errors
}

/// Nonblocking UART0 input, with no implicit echo.
/// # Errors
/// Reports overrun, parity, framing, break and receive FIFO errors.
pub fn receive(io: &mut impl Registers) -> Result<Option<u8>, Error> {
    let status = io.read(R::Status);
    if status & RX_ERRORS != 0 {
        return Err(Error::RxLine);
    }
    Ok((status & 1 != 0).then(|| io.read(R::UartData).to_le_bytes()[0]))
}

/// TIMM0 channel 0 uses external interrupt 9.
pub const TIMER_IRQ: u32 = 9;

/// Start the 100 ms periodic interrupt. The caller owns the NVIC line.
/// # Errors
/// Returns a readback error if the period or mode does not latch.
pub fn start_timer(io: &mut impl Registers, clocks: Clocks) -> Result<(), Error> {
    let count = clocks.bus_ms * 100;
    io.write(R::Control, 0);
    io.read(R::Eoi);
    // TIM_Init selects periodic mode while disabled, before LoadCount.
    io.write(R::Control, 2);
    if io.read(R::Control) & 0x3f != 2 {
        io.write(R::Control, 0);
        return Err(Error::Readback);
    }
    io.write(R::Load, count);
    if io.read(R::Load) != count {
        io.write(R::Control, 0);
        return Err(Error::Readback);
    }
    io.write(R::Control, 3);
    if io.read(R::Control) & 0x3f != 3 {
        io.write(R::Control, 0);
        return Err(Error::Readback);
    }
    Ok(())
}

/// Read EOI once. Spurious or stuck interrupts must not count as events.
pub fn ack_timer(io: &mut impl Registers) -> bool {
    if io.read(R::Pending) & 1 == 0 {
        return false;
    }
    io.read(R::Eoi);
    (0..8).any(|_| io.read(R::Pending) & 1 == 0)
}

fn bit(pin: u8) -> Result<u32, Error> {
    if pin >= 16 {
        return Err(Error::InvalidPin);
    }
    Ok(1 << pin)
}
fn gpio_mode(io: &mut impl Registers, port: Port, pin: u8) -> Result<(), Error> {
    update(io, R::Alt(port), 3 << (2 * pin), 1 << (2 * pin))
}
// Only a pin claimed under an explicit debug-reuse plan can remap PC0..4.
fn application_pin(port: Port, pin: u8) -> Result<(), Error> {
    // Card supply is unverified. For PD6 require the checked GPIO handoff.
    if matches!(
        (port, pin),
        (Port::C, 0..=4) | (Port::A, 8..=10) | (Port::D, 6..=11)
    ) {
        return Err(Error::InvalidPin);
    }
    Ok(())
}

/// Configure an owned non-debug GPIO for input, optionally with pull-up.
/// # Errors
/// Rejects invalid pins or failed register updates.
pub fn gpio_input(
    io: &mut impl Registers,
    port: Port,
    pin: u8,
    pull_up: bool,
) -> Result<(), Error> {
    application_pin(port, pin)?;
    configure_input(io, port, pin, pull_up)
}

fn configure_input(
    io: &mut impl Registers,
    port: Port,
    pin: u8,
    pull_up: bool,
) -> Result<(), Error> {
    let b = bit(pin)?;
    update(io, R::Direction(port), b, b)?;
    update(io, R::Pull(port), b, if pull_up { b } else { 0 })?;
    gpio_mode(io, port, pin)
}

/// Preload and verify the latch before driving an owned non-debug GPIO.
/// # Errors
/// Rejects invalid pins or failed register updates.
pub fn gpio_output(io: &mut impl Registers, port: Port, pin: u8, high: bool) -> Result<(), Error> {
    application_pin(port, pin)?;
    configure_output(io, port, pin, high)
}

fn configure_output(io: &mut impl Registers, port: Port, pin: u8, high: bool) -> Result<(), Error> {
    let b = bit(pin)?;
    update(io, R::Direction(port), b, b)?;
    write_latch(io, port, pin, high)?;
    update(io, R::Pull(port), b, 0)?;
    gpio_mode(io, port, pin)?;
    update(io, R::Direction(port), b, 0)
}

/// Set a non-debug output through atomic set/reset and verify the latch.
/// # Errors
/// Rejects invalid or protected pins and failed latch readback.
pub fn gpio_write(io: &mut impl Registers, port: Port, pin: u8, high: bool) -> Result<(), Error> {
    application_pin(port, pin)?;
    write_latch(io, port, pin, high)
}

fn write_latch(io: &mut impl Registers, port: Port, pin: u8, high: bool) -> Result<(), Error> {
    let b = bit(pin)?;
    io.write(R::SetReset(port), if high { b } else { b << 16 });
    if (io.read(R::Data(port)) & b != 0) != high {
        return Err(Error::Readback);
    }
    Ok(())
}

/// Sample an owned pin.
/// # Errors
/// Rejects a pin outside the bank or on the unmanaged card supply.
pub fn gpio_read(io: &mut impl Registers, port: Port, pin: u8) -> Result<bool, Error> {
    if matches!((port, pin), (Port::A, 8..=10)) {
        return Err(Error::InvalidPin);
    }
    let b = bit(pin)?;
    // IODR[31:16] samples the pads. IODR[15:0] is the output latch.
    Ok((io.read(R::Data(port)) >> 16) & b != 0)
}
