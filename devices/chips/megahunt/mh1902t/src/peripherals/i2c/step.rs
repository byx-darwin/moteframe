//! Cooperative single-master I²C0 on PB0/SCL and PB1/SDA (ALT0).
//!
//! Use one owner in the main loop or a task, with exclusive access to the
//! register bank. Keep power, clocks and the route reserved until reset.
//! The owner schedules devices between transactions, never across a repeated
//! START. No interrupts, callbacks, DMA, allocation or automatic retries.
//!
//! Drive each operation to [`Step::Done`]. Use one wrapping monotonic u32
//! clock, in caller ticks, with gaps below half a cycle. A timeout covers the
//! whole operation including STOP and disable. Cleanup after a fault gets a
//! separate window of the same length. Each window also expires after 4096
//! calls if time stalls. Keep servicing a cancelled operation.

use super::{
    CLEAR, CON, Clocks, DATA, ENABLE, ENABLED, GATE, NormalAddress7, Port, R, READ, RESTART,
    Registers, STATUS, STOP, TARGET, flags, settings, update,
};
use crate::{Conflict, PinPlan, Route};
use ControllerError as E;
use core::fmt;
pub use moteframe_i2c::controller::ControllerError;

const PAD_FIELDS: u32 = 0xf;
const ENABLE_BITS: u32 = 3;
const GATES: u32 = GATE | (1 << 20);
const MASTER: u32 = 1 << 5;
const ACTIVE: u32 = 0x61; // aggregate, master or slave activity
const TX_SPACE: u32 = 2;
const TX_EMPTY: u32 = 4;
const RX_DATA: u32 = 8;
const RX_FULL: u32 = 16;
const MAX_POLLS: u16 = 4096;

/// First failure. A submitted command may already have taken effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// Cancellation observed before terminal completion.
    Cancelled,
    /// Bus, configuration or deadline error.
    Controller(ControllerError),
}

/// All failures quarantine the bus, including those with successful cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    /// First observed cause.
    pub cause: Cause,
    /// Disable acknowledged, idle, FIFOs empty and both pins sampled high.
    /// This does not establish a STOP on a failed transfer.
    pub cleanup: Result<(), ControllerError>,
}

/// Exactly one terminal result per operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Step {
    /// Yield to the scheduler. Keep the bus powered and reserved.
    Pending,
    /// Only success publishes the entire receive buffer.
    Done(Result<(), Failure>),
    /// Already reported. No further MMIO.
    Retired,
}

/// Static PB0/PB1 reservation. A successful STOP hands this controller to
/// the next target, without returning its pins to the board.
#[must_use]
pub struct Bus<'a, I> {
    io: &'a mut I,
    clocks: Clocks,
    ready: bool,
}

impl<I> fmt::Debug for Bus<'_, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bus")
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

impl<'a, I: Registers> Bus<'a, I> {
    /// Atomically reserve both pads without MMIO. Supply external pull-ups,
    /// ALT0, exclusive I²C0 ownership and no alternate route or other master.
    /// Run [`Self::recover`] before the first transaction. Dropping this
    /// object retains both reservations.
    /// # Errors
    /// Either pad is unavailable in the shared plan.
    pub fn claim(plan: &mut PinPlan, io: &'a mut I, clocks: Clocks) -> Result<Self, Conflict> {
        plan.reserve(Route::I2c0)?;
        Ok(Self {
            io,
            clocks,
            ready: false,
        })
    }

    /// Admission state only. Every new operation checks hardware again.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Begin initialization or explicit recovery. Enable the two static
    /// clocks, request disable, wait for inactivity, reset only I²C0 and
    /// verify standard-mode timing and idle lines. Never pulse stuck pins.
    /// # Errors
    /// Invalid tick window or unsupported clock before any MMIO.
    pub fn recover(&mut self, now: u32, ticks: u32) -> Result<Transfer<'_, 'a, I>, E> {
        settings(self.clocks)?;
        Transfer::new(self, Stage::Power, &[], &mut [], now, ticks)
    }

    /// Start a write, read or write then repeated-START read with one final
    /// STOP. Pass an empty slice for an absent phase. Each present phase
    /// has 1..=255 bytes. Borrow both buffers until the operation ends.
    /// # Errors
    /// Refuse unverified reuse, bad lengths or ticks outside 1..=2³¹−1.
    pub fn start<'b>(
        &'b mut self,
        address: NormalAddress7,
        tx: &'b [u8],
        rx: &'b mut [u8],
        now: u32,
        ticks: u32,
    ) -> Result<Transfer<'b, 'a, I>, E> {
        if !self.ready {
            return Err(E::RecoveryRequired);
        }
        if (tx.is_empty() && rx.is_empty()) || tx.len() > 255 || rx.len() > 255 {
            return Err(E::InvalidLength);
        }
        let mut op = Transfer::new(self, Stage::Target, tx, rx, now, ticks)?;
        op.address = u32::from(address.get());
        Ok(op)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Power,
    Reset,
    Configure,
    Idle,
    Target,
    Enable,
    Command,
    Receive,
    Stop,
    Release,
    Cleanup(Cause),
    Retired,
}

/// One cooperative operation. Abandonment performs no I/O and leaves
/// [`Bus::ready`] false. Explicit recovery is mandatory before reuse.
/// The FIFO never holds a pointer into the borrowed slices.
#[must_use]
pub struct Transfer<'b, 'a, I> {
    bus: &'b mut Bus<'a, I>,
    tx: &'b [u8],
    rx: &'b mut [u8],
    address: u32,
    sent: usize,
    received: usize,
    stage: Stage,
    cancelled: bool,
    since: u32,
    ticks: u32,
    remaining: u16,
}

impl<I> fmt::Debug for Transfer<'_, '_, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transfer")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

fn route(io: &mut impl Registers) -> bool {
    io.read(R::Gate) & GATES == GATES && io.read(R::Alt(Port::B)) & PAD_FIELDS == 0
}

fn idle(status: u32) -> bool {
    status & (ACTIVE | TX_EMPTY | RX_DATA | RX_FULL) == TX_EMPTY
}

fn high(io: &mut impl Registers) -> bool {
    io.read(R::Data(Port::B)) & 0x3_0000 == 0x3_0000
}

fn off(io: &mut impl Registers) -> bool {
    io.read(ENABLE) & ENABLE_BITS == 0 && io.read(ENABLED) & 1 == 0
}

fn released(io: &mut impl Registers) -> bool {
    off(io) && idle(io.read(STATUS)) && high(io)
}

impl<'b, 'a, I: Registers> Transfer<'b, 'a, I> {
    fn new(
        bus: &'b mut Bus<'a, I>,
        stage: Stage,
        tx: &'b [u8],
        rx: &'b mut [u8],
        now: u32,
        ticks: u32,
    ) -> Result<Self, E> {
        if !(1..=0x7fff_ffff).contains(&ticks) {
            return Err(E::Timeout);
        }
        bus.ready = false;
        Ok(Self {
            bus,
            stage,
            tx,
            rx,
            address: 0,
            sent: 0,
            received: 0,
            cancelled: false,
            since: now,
            ticks,
            remaining: MAX_POLLS,
        })
    }

    /// Request cancellation without MMIO. The next step initiates cleanup.
    /// Does not replace an earlier error or undo a command already sent.
    pub fn cancel(&mut self) {
        if self.stage != Stage::Retired {
            self.cancelled = true;
        }
    }

    /// Advance once, with at most one `DATA_CMD` access and no wait loop.
    /// Latched failure wins, then cancellation, deadline, hardware result.
    /// Discard partial data on any error or abandonment.
    pub fn step(&mut self, now: u32) -> Step {
        if self.stage == Stage::Retired {
            return Step::Retired;
        }
        let expired = self.remaining == 0 || now.wrapping_sub(self.since) >= self.ticks;
        self.remaining = self.remaining.saturating_sub(1);
        if let Stage::Cleanup(cause) = self.stage {
            return self.cleanup(cause, expired);
        }
        let cause = if self.cancelled {
            Cause::Cancelled
        } else if expired {
            Cause::Controller(E::Timeout)
        } else {
            match self.advance() {
                Ok(Stage::Retired) => {
                    self.stage = Stage::Retired;
                    self.bus.ready = true;
                    return Step::Done(Ok(()));
                }
                Ok(next) => {
                    self.stage = next;
                    return Step::Pending;
                }
                Err(e) => Cause::Controller(e),
            }
        };
        let io = &mut *self.bus.io;
        // A disable request can be outstanding even before ENABLE_STATUS
        // changes. Do not issue it twice while awaiting the acknowledgement.
        if matches!(
            self.stage,
            Stage::Enable | Stage::Command | Stage::Receive | Stage::Stop
        ) && io.read(R::Gate) & GATE != 0
        {
            io.write(ENABLE, 0);
        }
        self.stage = Stage::Cleanup(cause);
        self.since = now;
        // The immediate release check below is cleanup poll number one.
        self.remaining = MAX_POLLS - 1;
        self.cleanup(cause, false)
    }

    fn cleanup(&mut self, cause: Cause, expired: bool) -> Step {
        let io = &mut *self.bus.io;
        let result = if !route(io) {
            Err(E::BusStuck)
        } else if expired {
            Err(E::Timeout)
        } else if released(io) {
            Ok(())
        } else if self.remaining == 0 {
            Err(E::Timeout)
        } else {
            return Step::Pending;
        };
        self.stage = Stage::Retired;
        Step::Done(Err(Failure {
            cause,
            cleanup: result,
        }))
    }

    fn advance(&mut self) -> Result<Stage, E> {
        let io = &mut *self.bus.io;
        if self.stage == Stage::Power {
            update(io, R::Gate, GATES, GATES).map_err(|_| E::BusStuck)?;
        }
        if !route(io) {
            return Err(E::BusStuck);
        }
        match self.stage {
            Stage::Power => {
                io.write(ENABLE, 0);
                Ok(Stage::Reset)
            }
            Stage::Reset => {
                if !off(io) || io.read(STATUS) & ACTIVE != 0 {
                    return Ok(Stage::Reset);
                }
                io.write(R::Reset, GATE);
                Ok(Stage::Configure)
            }
            Stage::Configure => {
                if !off(io) {
                    return Ok(Stage::Configure);
                }
                for (reg, value) in settings(self.bus.clocks)? {
                    io.write(reg, value);
                    if io.read(reg) != value {
                        return Err(E::BusStuck);
                    }
                }
                io.read(CLEAR);
                Ok(Stage::Idle)
            }
            Stage::Idle => {
                let raw = flags(io)?;
                let done = released(io);
                if (raw | flags(io)?) & STOP != 0 {
                    return Err(E::BusStuck);
                }
                Ok(if done { Stage::Retired } else { Stage::Idle })
            }
            Stage::Target => {
                if !released(io) {
                    return Ok(Stage::Target);
                }
                for (reg, value) in settings(self.bus.clocks)? {
                    if io.read(reg) != value {
                        return Err(E::BusStuck);
                    }
                }
                flags(io)?;
                io.write(TARGET, self.address);
                if io.read(TARGET) != self.address {
                    return Err(E::BusStuck);
                }
                io.read(CLEAR);
                if flags(io)? & STOP != 0 {
                    return Err(E::IncompleteRead);
                }
                io.write(ENABLE, 1);
                Ok(Stage::Enable)
            }
            Stage::Release => {
                let done = released(io);
                flags(io)?;
                Ok(if done { Stage::Retired } else { Stage::Release })
            }
            Stage::Enable | Stage::Command | Stage::Receive | Stage::Stop => self.exchange(),
            Stage::Cleanup(_) | Stage::Retired => Err(E::RecoveryRequired),
        }
    }

    fn exchange(&mut self) -> Result<Stage, E> {
        let io = &mut *self.bus.io;
        if io.read(ENABLE) & ENABLE_BITS != 1
            || io.read(TARGET) != self.address
            || io.read(CON) != 0x63
        {
            return Err(E::BusStuck);
        }
        if io.read(ENABLED) & 1 == 0 {
            return if self.stage == Stage::Enable {
                Ok(Stage::Enable)
            } else {
                Err(E::BusStuck)
            };
        }
        let before = flags(io)?;
        let status = io.read(STATUS);
        let stopped = (before | flags(io)?) & STOP != 0;
        if self.stage == Stage::Stop {
            // Only retire on an idle snapshot taken *after* STOP.
            if before & STOP == 0 || !idle(status) {
                return Ok(Stage::Stop);
            }
            io.write(ENABLE, 0);
            return Ok(Stage::Release);
        }
        if self.stage == Stage::Receive {
            let last = self.received + 1 == self.rx.len();
            if stopped && !last {
                return Err(E::IncompleteRead);
            }
            // If STOP overtook STATUS, resample without a second READ.
            if status & RX_DATA == 0 {
                return if before & STOP != 0 {
                    Err(E::IncompleteRead)
                } else {
                    Ok(Stage::Receive)
                };
            }
            self.rx[self.received] = io.read(DATA).to_le_bytes()[0];
            self.received += 1;
            return Ok(if last { Stage::Stop } else { Stage::Command });
        }
        if stopped || status & (RX_DATA | RX_FULL) != 0 {
            return Err(E::IncompleteRead);
        }
        if self.stage == Stage::Enable && (!idle(status) || !high(io)) {
            return Ok(Stage::Enable);
        }
        // Do not launch a tail byte as an independent transaction. Wait
        // for master activity or a queued prefix, even if TFNF is set.
        if self.stage == Stage::Command && status & (MASTER | TX_EMPTY) == TX_EMPTY {
            return Ok(Stage::Command);
        }
        if status & TX_SPACE == 0 {
            return Ok(self.stage);
        }
        if self.sent < self.tx.len() {
            let byte = u32::from(self.tx[self.sent]);
            self.sent += 1;
            let end = self.sent == self.tx.len() && self.rx.is_empty();
            io.write(DATA, byte | if end { STOP } else { 0 });
            Ok(if end { Stage::Stop } else { Stage::Command })
        } else {
            let restart = if self.received == 0 && self.sent != 0 {
                RESTART
            } else {
                0
            };
            let stop = if self.received + 1 == self.rx.len() {
                STOP
            } else {
                0
            };
            io.write(DATA, READ | restart | stop);
            Ok(Stage::Receive)
        }
    }
}
