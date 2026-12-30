//! Interrupt-driven 8N1 UARTs without flow control, DMA or automatic retry.
//!
//! Reserve the route and serialize the driver, IRQ and shared gate/mux
//! registers. The caller owns NVIC masking and priority. All buffers are
//! copied during the call. Use the enabled port's alias and IRQ number.
use super::{Clocks, Port, RX_ERRORS, Register as R, Registers, reg, update};
use core::{fmt, marker::PhantomData};

pub(super) mod sealed {
    use super::Port;

    // Only the reviewed chip mappings may construct peripheral addresses.
    pub trait Mapping {
        const NAME: &'static str;
        const BASE: u32;
        const CLOCK: u32;
        const PORT: Port;
        const RX: u32;
        const TX: u32;
        const TX_ALT: u32;
    }
}

/// An enabled UART with a fixed register bank, pin route and interrupt.
pub trait Instance: sealed::Mapping {
    /// External interrupt number, excluding the core vectors.
    const IRQ: u32;
}

const GPIO: u32 = 1 << 20;
const RX_IRQ: u32 = 0x05;
const TX_IRQ: u32 = 0x02;
const FIFO: usize = 16;
const FORMAT: u32 = 3;
const TEMT: u32 = 1 << 6;
const DLAB: u32 = 1 << 7;
const BUSY: u32 = 1;
// MMIO sample limit, not a delay in ticks. The UART IRQ is masked during setup.
const SETUP_POLLS: usize = 32;

/// Immediate request rejection or first failure of the active stream.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    /// RX needs storage. Full duplex also requires TX capacity.
    Capacity,
    /// Invalid baud rate, divider out of range or more than 3% error.
    Baud,
    /// Already active, clock in use, or TX not physically idle on stop.
    Busy,
    /// Port has not started or has stopped.
    NotRunning,
    /// A fault has invalidated the stream.
    RecoveryRequired,
    /// Register configuration could not be confirmed.
    Readback,
    /// Insufficient free TX slots. The entire request was rejected.
    Full,
    /// LSR receive error bits (overrun, parity, framing, break, FIFO).
    Line(u8),
    /// The RX software queue filled. No partial stream will be delivered.
    Overflow,
    /// Unsupported interrupt or asserted without progress. Contains IIR ID.
    Interrupt(u8),
    /// The owner expired its transmission deadline.
    TxTimeout,
    /// Terminal isolation requested without a coordinated stop.
    Aborted,
}

/// First failed check during setup, before any rollback. No status register
/// is read twice to obtain a diagnostic. See also [`Uart::isolated`].
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum StartError {
    /// This object is already running.
    Running,
    /// A previous fault requires explicit recovery or reset.
    RecoveryRequired,
    /// No receive storage, or no transmit storage for a full-duplex call.
    Capacity,
    /// No suitable divider for this clock and baud.
    Baud,
    /// The clock was already enabled. Ownership cannot be assumed.
    ClockInUse,
    /// GPIO clock or the TX pad input isolation could not be verified.
    TxPad,
    /// APB gate enable did not latch.
    Gate,
    /// UART pin selection did not latch.
    Mux,
    /// Reset did not leave the idle UART in the normal register bank.
    NotReady,
    /// The divisor bank could not be selected.
    Dlab,
    /// DLL or DLH did not match.
    Divisor,
    /// The divisor bank did not close.
    Bank,
    /// The line configuration was not 8N1.
    Format,
    /// Interrupt masking failed.
    Mask,
    /// FIFO enable was not observed.
    Fifo,
    /// Initial LSR error bits, from the single status sample.
    Line(u8),
    /// The transmitter was not idle after reset.
    NotIdle,
    /// RX and line status interrupt enable failed.
    Arm,
}

impl StartError {
    fn kind(self) -> Error {
        match self {
            Self::Running | Self::ClockInUse => Error::Busy,
            Self::RecoveryRequired => Error::RecoveryRequired,
            Self::Capacity => Error::Capacity,
            Self::Baud => Error::Baud,
            _ => Error::Readback,
        }
    }
}

/// Last interrupted stream. Retained through recovery until the next fault.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Fault {
    /// First failure, even when quiescing also fails.
    pub cause: Error,
    /// Unconsumed software bytes invalidated, excluding any pending FIFO.
    pub discarded_rx: usize,
    /// Queued bytes never handed to the transmitter.
    pub unsent: usize,
    /// At least one byte submitted since the last confirmed physical idle.
    pub tx_uncertain: bool,
    /// Could not verify interrupt masking or register rollback.
    pub cleanup_failed: bool,
}

struct Ring<const N: usize> {
    data: [u8; N],
    head: usize,
    len: usize,
}
impl<const N: usize> Ring<N> {
    const fn new() -> Self {
        Self {
            data: [0; N],
            head: 0,
            len: 0,
        }
    }
    fn push(&mut self, byte: u8) {
        // Callers preflight capacity. start() rejects N == 0.
        self.data[(self.head + self.len) % N] = byte;
        self.len += 1;
    }
    fn pop(&mut self) -> u8 {
        let byte = self.data[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        byte
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Closed,
    Running,
    Faulted,
    Settling,
    Isolated,
}

/// Static software rings in bytes. Use one instance for both task and IRQ.
pub struct Uart<P: Instance, const RX: usize, const TX: usize> {
    instance: PhantomData<P>,
    rx: Ring<RX>,
    tx: Ring<TX>,
    state: State,
    divisor: u32,
    saved_pins: u32,
    acquired: u32,
    in_flight: bool,
    fault: Option<Fault>,
    rejected: u32,
    overflows: u32,
}

impl<P: Instance, const RX: usize, const TX: usize> fmt::Debug for Uart<P, RX, TX> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(P::NAME)
            .field("state", &self.state)
            .field("rx_len", &self.rx.len)
            .field("tx_len", &self.tx.len)
            .finish_non_exhaustive()
    }
}

fn divider(bus: u32, baud: u32) -> Result<u32, Error> {
    if !(1..=4_500_000).contains(&baud) {
        return Err(Error::Baud);
    }
    // Rounding the divider alone does not minimize baud error. Compare
    // |PCLK - 16 * baud * d| / d at both legal neighbours without truncation.
    let unit = baud * 16;
    let low = (bus / unit).clamp(1, 65_535);
    let high = (low + 1).min(65_535);
    // unit * high <= max(PCLK + unit, 2 * unit) with PCLK <= 144 MHz.
    let error = |d| u64::from(bus.abs_diff(unit * d));
    let div = if error(low) * u64::from(high) <= error(high) * u64::from(low) {
        low
    } else {
        high
    };
    if error(div) * 100 > u64::from(unit * div) * 3 {
        return Err(Error::Baud);
    }
    Ok(div)
}

impl<P: Instance, const RX: usize, const TX: usize> Default for Uart<P, RX, TX> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Instance, const RX: usize> Uart<P, RX, 0> {
    /// Start a passive receiver with the UART IRQ disabled. Reserve both pads, enable
    /// GPIO and park the TX pad as a floating GPIO input beforehand.
    /// The caller owns that input until after stop. No TX queue or TX interrupt.
    /// # Errors
    /// As for [`Self::start`]. Reject a connected or driven TX pad before MMIO writes.
    pub fn start_rx_only(
        &mut self,
        io: &mut impl Registers,
        clock: Clocks,
        baud: u32,
    ) -> Result<(), Error> {
        self.start_rx_only_detailed(io, clock, baud)
            .map_err(StartError::kind)
    }

    /// Same ownership, pin and IRQ requirements as [`Self::start_rx_only`].
    /// # Errors
    /// Returns the original setup failure even if rollback also failed.
    /// A failed rollback leaves [`Self::isolated`] set until reset.
    pub fn start_rx_only_detailed(
        &mut self,
        io: &mut impl Registers,
        clock: Clocks,
        baud: u32,
    ) -> Result<(), StartError> {
        self.open(io, clock, baud)
    }
}

impl<P: Instance, const RX: usize, const TX: usize> Uart<P, RX, TX> {
    const ALT: R = R::Alt(P::PORT);
    const RX_PIN: u32 = 3 << (2 * P::RX);
    const TX_PIN: u32 = 3 << (2 * P::TX);
    const MUX: u32 = Self::RX_PIN | if TX == 0 { 0 } else { Self::TX_PIN };
    const ROUTE: u32 = if TX == 0 { 0 } else { P::TX_ALT << (2 * P::TX) };
    const DATA: R = reg(P::BASE); // RBR / THR or DLL
    const IER: R = reg(P::BASE + 4); // or DLH
    const IIR: R = reg(P::BASE + 8); // FCR on write
    const LCR: R = reg(P::BASE + 12);
    const LSR: R = reg(P::BASE + 20);
    const USR: R = reg(P::BASE + 0x7c);
    const SFE: R = reg(P::BASE + 0x98);

    fn tx_detached(io: &mut impl Registers) -> bool {
        io.read(Self::ALT) & Self::TX_PIN == 1 << (2 * P::TX)
            && io.read(R::Direction(P::PORT)) & (1 << P::TX) != 0
            && io.read(R::Pull(P::PORT)) & (1 << P::TX) == 0
    }

    fn mask(io: &mut impl Registers, bits: u32) -> Result<(), Error> {
        Self::set_interrupts(io, bits).map_err(StartError::kind)
    }

    fn set_interrupts(io: &mut impl Registers, bits: u32) -> Result<(), StartError> {
        // Never touch the divisor bank as if it were IER.
        if io.read(Self::LCR) & 0xff != FORMAT {
            return Err(StartError::Format);
        }
        io.write(Self::IER, bits);
        if io.read(Self::IER) & 0x8f != bits {
            return Err(if bits == 0 {
                StartError::Mask
            } else {
                StartError::Arm
            });
        }
        Ok(())
    }

    fn reset_port(io: &mut impl Registers) -> Result<(), StartError> {
        // SOFT_RST1 is write-only. The APB write alone does not establish that
        // LCR will accept the next write. Require two consecutive idle samples
        // in the normal bank, without consuming line errors or received data.
        io.write(R::Reset, P::CLOCK);
        let mut ready = false;
        for _ in 0..SETUP_POLLS {
            let idle = io.read(Self::LCR) & DLAB == 0 && io.read(Self::USR) & BUSY == 0;
            if ready && idle {
                return Ok(());
            }
            ready = idle;
        }
        Err(StartError::NotReady)
    }

    fn write_line(io: &mut impl Registers, value: u32) -> bool {
        // Only repeat reads. Offsets 0/4 alias THR/IER until DLAB is confirmed.
        io.write(Self::LCR, value);
        (0..SETUP_POLLS).any(|_| io.read(Self::LCR) & 0xff == value)
    }

    // Leave interrupt sources disabled until the owner commits the new stream.
    fn program(io: &mut impl Registers, divisor: u32) -> Result<(), StartError> {
        Self::reset_port(io)?;
        if !Self::write_line(io, DLAB) {
            return Err(StartError::Dlab);
        }
        io.write(Self::DATA, divisor & 255);
        io.write(Self::IER, divisor >> 8);
        let ok =
            io.read(Self::DATA) & 255 == divisor & 255 && io.read(Self::IER) & 255 == divisor >> 8;
        let closed = Self::write_line(io, 0);
        if !ok {
            return Err(StartError::Divisor);
        }
        if !closed {
            return Err(StartError::Bank);
        }
        if !Self::write_line(io, FORMAT) {
            return Err(StartError::Format);
        }
        Self::set_interrupts(io, 0)?;
        // Enable and flush both FIFOs, trigger on one received byte / TX empty.
        io.write(Self::IIR, 7);
        if io.read(Self::SFE) & 1 == 0 {
            return Err(StartError::Fifo);
        }
        let status = io.read(Self::LSR);
        if status & RX_ERRORS != 0 {
            return Err(StartError::Line((status & RX_ERRORS).to_le_bytes()[0]));
        }
        if status & TEMT == 0 {
            return Err(StartError::NotIdle);
        }
        Ok(())
    }

    // Never probe a gated port or allow recovery to reconnect a TX pad.
    fn owns_route(io: &mut impl Registers) -> bool {
        io.read(R::Gate) & (P::CLOCK | GPIO) == P::CLOCK | GPIO
            && io.read(Self::ALT) & Self::MUX == Self::ROUTE
            && (TX != 0 || Self::tx_detached(io))
    }

    /// Construct an inactive port without touching hardware.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            instance: PhantomData,
            rx: Ring::new(),
            tx: Ring::new(),
            state: State::Closed,
            divisor: 0,
            saved_pins: 0,
            acquired: 0,
            in_flight: false,
            fault: None,
            rejected: 0,
            overflows: 0,
        }
    }

    /// Last fault, not a log of payload bytes.
    #[must_use]
    pub const fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Count of TX requests rejected for lack of space (saturating).
    #[must_use]
    pub const fn rejected(&self) -> u32 {
        self.rejected
    }

    /// Count of software RX overflows (saturating).
    #[must_use]
    pub const fn overflows(&self) -> u32 {
        self.overflows
    }

    /// Terminal isolation or failed rollback requires reset. Never reuse the route.
    #[must_use]
    pub const fn isolated(&self) -> bool {
        matches!(self.state, State::Isolated)
    }

    fn running(&self) -> Result<(), Error> {
        match self.state {
            State::Running => Ok(()),
            State::Closed => Err(Error::NotRunning),
            _ => Err(Error::RecoveryRequired),
        }
    }

    /// Reserve both pads before calling, with the UART IRQ disabled. Keep the clock
    /// stable. For multiple users, enable GPIO once before starting them.
    /// Otherwise the first starter owns that gate and must stop last.
    /// # Errors
    /// Reject bad inputs and an occupied UART before writes. Failed setup
    /// restores only our pins and gates or isolates the port on cleanup failure.
    pub fn start(
        &mut self,
        io: &mut impl Registers,
        clock: Clocks,
        baud: u32,
    ) -> Result<(), Error> {
        self.start_detailed(io, clock, baud)
            .map_err(StartError::kind)
    }

    /// Start full duplex with the same ownership requirements as [`Self::start`].
    /// # Errors
    /// Returns the first setup failure, including any read-to-clear line bits.
    /// Check [`Self::isolated`] independently for a failed rollback.
    pub fn start_detailed(
        &mut self,
        io: &mut impl Registers,
        clock: Clocks,
        baud: u32,
    ) -> Result<(), StartError> {
        if TX == 0 {
            return Err(StartError::Capacity);
        }
        self.open(io, clock, baud)
    }

    fn open(
        &mut self,
        io: &mut impl Registers,
        clock: Clocks,
        baud: u32,
    ) -> Result<(), StartError> {
        if self.state != State::Closed {
            return Err(if self.state == State::Running {
                StartError::Running
            } else {
                StartError::RecoveryRequired
            });
        }
        if RX == 0 {
            return Err(StartError::Capacity);
        }
        let div = divider(clock.bus_ms * 1000, baud).map_err(|_| StartError::Baud)?;
        let gate = io.read(R::Gate);
        if gate & P::CLOCK != 0 {
            return Err(StartError::ClockInUse);
        }
        if TX == 0 && (gate & GPIO == 0 || !Self::tx_detached(io)) {
            return Err(StartError::TxPad);
        }
        self.acquired = (P::CLOCK | GPIO) & !gate;
        self.divisor = div;
        if update(io, R::Gate, P::CLOCK | GPIO, P::CLOCK | GPIO).is_err() {
            let failed = update(io, R::Gate, self.acquired, 0).is_err();
            self.rollback(Error::Readback, failed);
            return Err(StartError::Gate);
        }
        self.saved_pins = io.read(Self::ALT) & Self::MUX;
        let result = if update(io, Self::ALT, Self::MUX, Self::ROUTE).is_err() {
            Err(StartError::Mux)
        } else if TX == 0 && !Self::tx_detached(io) {
            Err(StartError::TxPad)
        } else {
            Self::program(io, div).and_then(|()| Self::set_interrupts(io, RX_IRQ))
        };
        if let Err(cause) = result {
            let failed = self.restore(io);
            let error = match cause {
                StartError::Line(bits) => Error::Line(bits),
                _ => Error::Readback,
            };
            self.rollback(error, failed);
            return Err(cause);
        }
        self.state = State::Running;
        Ok(())
    }

    fn restore(&self, io: &mut impl Registers) -> bool {
        let pins = update(io, Self::ALT, Self::MUX, self.saved_pins);
        let gate = update(io, R::Gate, self.acquired, 0);
        pins.is_err() || gate.is_err()
    }

    fn rollback(&mut self, cause: Error, failed: bool) {
        self.state = if failed {
            State::Isolated
        } else {
            State::Closed
        };
        self.fault = Some(Fault {
            cause,
            discarded_rx: 0,
            unsent: 0,
            tx_uncertain: false,
            cleanup_failed: failed,
        });
    }

    fn invalidate(&mut self, cause: Error, cleanup_failed: bool) -> Error {
        self.fault = Some(Fault {
            cause,
            discarded_rx: self.rx.len,
            unsent: self.tx.len,
            tx_uncertain: self.in_flight,
            cleanup_failed,
        });
        self.rx.len = 0;
        self.tx.len = 0;
        cause
    }

    fn trip(&mut self, io: &mut impl Registers, cause: Error) -> Error {
        self.state = State::Faulted;
        self.invalidate(cause, Self::mask(io, 0).is_err())
    }

    fn recovery_failed(&mut self, io: &mut impl Registers, error: StartError) -> Error {
        let failed = match error {
            // Do not retry an unconfirmed IER write. Later setup checks
            // already have a confirmed mask and never touched IER again.
            StartError::Mask => true,
            StartError::Fifo | StartError::Line(_) | StartError::NotIdle => false,
            _ => Self::mask(io, 0).is_err(),
        };
        if let Some(fault) = &mut self.fault {
            fault.cleanup_failed |= failed;
        }
        error.kind()
    }

    /// Copy a complete request and arm the TX interrupt. Acceptance does
    /// not imply wire completion. Use [`Self::tx_idle`] before sleeping.
    /// # Errors
    /// Reject an unavailable port or insufficient space without partial enqueue.
    pub fn enqueue(&mut self, io: &mut impl Registers, bytes: &[u8]) -> Result<(), Error> {
        self.running()?;
        if bytes.len() > TX - self.tx.len {
            self.rejected = self.rejected.saturating_add(1);
            return Err(Error::Full);
        }
        let arm = self.tx.len == 0 && !bytes.is_empty();
        for &b in bytes {
            self.tx.push(b);
        }
        if arm {
            Self::mask(io, RX_IRQ | TX_IRQ).map_err(|e| self.trip(io, e))?;
        }
        Ok(())
    }

    /// Copy up to the destination capacity. Returns zero when empty.
    /// # Errors
    /// An inactive or faulted stream leaves the destination unchanged.
    pub fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error> {
        self.running()?;
        let n = self.rx.len.min(dst.len());
        for byte in &mut dst[..n] {
            *byte = self.rx.pop();
        }
        Ok(n)
    }

    fn status(&mut self, io: &mut impl Registers) -> Result<u32, Error> {
        // LSR can clear line errors. Every reader must account for them.
        let lsr = io.read(Self::LSR);
        if lsr & RX_ERRORS != 0 {
            return Err(self.trip(io, Error::Line((lsr & RX_ERRORS).to_le_bytes()[0])));
        }
        Ok(lsr)
    }

    /// Service one interrupt cause and at most one FIFO of bytes. More work
    /// retriggers the UART IRQ. Disable that NVIC line on error until explicit recovery.
    /// # Errors
    /// Fail closed on line loss, overflow, stuck or unexpected interrupts.
    pub fn on_interrupt(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.running()?;
        if io.read(Self::LCR) & 255 != FORMAT {
            return Err(self.trip(io, Error::Readback));
        }
        let id = (io.read(Self::IIR) & 15).to_le_bytes()[0];
        match id {
            1 => {}
            4 | 6 | 12 => {
                for i in 0..FIFO {
                    if self.status(io)? & 1 == 0 {
                        if i == 0 {
                            return Err(self.trip(io, Error::Interrupt(id)));
                        }
                        break;
                    }
                    if self.rx.len == RX {
                        self.overflows = self.overflows.saturating_add(1);
                        return Err(self.trip(io, Error::Overflow));
                    }
                    self.rx.push(io.read(Self::DATA).to_le_bytes()[0]);
                }
            }
            2 if TX == 0 || self.tx.len == 0 => return Err(self.trip(io, Error::Interrupt(id))),
            2 => {
                for i in 0..FIFO {
                    if self.tx.len == 0 {
                        break;
                    }
                    if io.read(Self::USR) & 2 == 0 {
                        if i == 0 {
                            return Err(self.trip(io, Error::Interrupt(id)));
                        }
                        break;
                    }
                    self.in_flight = true;
                    io.write(Self::DATA, u32::from(self.tx.pop()));
                }
                if self.tx.len == 0 {
                    Self::mask(io, RX_IRQ).map_err(|e| self.trip(io, e))?;
                }
            }
            _ => return Err(self.trip(io, Error::Interrupt(id))),
        }
        Ok(())
    }

    /// True only after both the software queue and shift register are empty.
    /// # Errors
    /// Reject an inactive port and surface even read-to-clear RX errors.
    pub fn tx_idle(&mut self, io: &mut impl Registers) -> Result<bool, Error> {
        self.running()?;
        if self.status(io)? & TEMT != 0 {
            self.in_flight = false;
            return Ok(self.tx.len == 0);
        }
        Ok(false)
    }

    /// Expire the owner's current TX deadline. There is one stream, no
    /// stored timer or deferred callback. Completion at the deadline wins.
    /// # Errors
    /// A pending transfer is quarantined. Inspect [`Self::fault`] for certainty.
    pub fn expire_tx(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        if self.tx_idle(io)? {
            return Ok(());
        }
        Err(self.trip(io, Error::TxTimeout))
    }

    /// Discard both FIFOs and the partial stream. Hold the UART IRQ masked and
    /// invalidate any partial frames. Reset may truncate an in-flight byte.
    /// Finish after a caller-defined quiet interval with [`Self::finish_recovery`].
    /// # Errors
    /// Only a faulted port with unchanged routing may start recovery.
    pub fn begin_recovery(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        match self.state {
            State::Running | State::Settling => return Err(Error::Busy),
            State::Closed => return Err(Error::NotRunning),
            State::Isolated => return Err(Error::RecoveryRequired),
            State::Faulted => {}
        }
        if !Self::owns_route(io) {
            return Err(Error::Readback);
        }
        Self::program(io, self.divisor).map_err(|e| self.recovery_failed(io, e))?;
        self.in_flight = false;
        self.state = State::Settling;
        Ok(())
    }

    /// True between a successful reset and verification of the quiet interval.
    #[must_use]
    pub const fn settling(&self) -> bool {
        matches!(self.state, State::Settling)
    }

    /// Confirm there is no residual byte, active receiver or line error
    /// before rearming. Keep the UART IRQ disabled until pending NVIC state is clear.
    /// This verifies local UART state, not a remote peer's protocol boundary.
    /// # Errors
    /// Activity during reset leaves the stream faulted and preserves its first cause.
    pub fn finish_recovery(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        if !self.settling() {
            return Err(Error::RecoveryRequired);
        }
        self.state = State::Faulted;
        if !Self::owns_route(io)
            || io.read(Self::LSR) & (TEMT | RX_ERRORS | 1) != TEMT
            || io.read(Self::USR) & BUSY != 0
        {
            return Err(Error::Readback);
        }
        Self::set_interrupts(io, RX_IRQ).map_err(|e| self.recovery_failed(io, e))?;
        self.state = State::Running;
        Ok(())
    }

    /// Reset and rearm immediately with an independently quiesced peer.
    /// Otherwise use [`Self::begin_recovery`] and [`Self::finish_recovery`].
    /// # Errors
    /// Propagates either step's failure. No data is replayed. Keep the UART IRQ
    /// disabled on failure and resynchronize any higher-level protocol.
    pub fn recover(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.begin_recovery(io)?;
        self.finish_recovery(io)
    }

    /// Terminal shutdown when the peer cannot be quiesced. Disable the UART IRQ
    /// first. Mask local sources, keep the route and clock owned until reset
    /// and record any discarded or uncertain bytes. Never waits for the peer.
    /// # Errors
    /// An inactive port is untouched. Mask failure still isolates the route.
    pub fn isolate(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.running()?;
        self.state = State::Isolated;
        let masked = Self::owns_route(io) && Self::mask(io, 0).is_ok();
        self.invalidate(Error::Aborted, !masked);
        if masked { Ok(()) } else { Err(Error::Readback) }
    }

    /// Stop under IRQ exclusion. The caller must first quiesce the peer.
    /// # Errors
    /// Reject pending TX or unread RX. A lost route or failed restore isolates the port.
    pub fn stop(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        self.running()?;
        if !Self::owns_route(io) {
            self.state = State::Isolated;
            return Err(self.invalidate(Error::Readback, true));
        }
        // Do not gate GPIO beneath another live UART when stopping out of order.
        if self.acquired & GPIO != 0 && io.read(R::Gate) & (0b111 & !P::CLOCK) != 0 {
            return Err(Error::Busy);
        }
        if self.status(io)? & (TEMT | 1) != TEMT
            || io.read(Self::USR) & BUSY != 0
            || self.rx.len != 0
            || self.tx.len != 0
        {
            return Err(Error::Busy);
        }
        self.in_flight = false;
        if let Err(error) = Self::mask(io, 0) {
            self.state = State::Isolated;
            return Err(self.invalidate(error, true));
        }
        if self.restore(io) {
            self.rollback(Error::Readback, true);
            return Err(Error::Readback);
        }
        self.state = State::Closed;
        Ok(())
    }
}
