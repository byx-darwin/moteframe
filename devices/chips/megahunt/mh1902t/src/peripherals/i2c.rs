//! I²C0 standard-mode single master on PB0/PB1, external pull-ups required.
use super::{Clocks, Port, Register as R, Registers, reg, update};
use moteframe_i2c::controller::ControllerError as E;
pub use moteframe_i2c::{NormalAddress7, controller::Controller};
#[cfg(feature = "i2c-step")]
pub mod step;

const GATE: u32 = 1 << 18;
const CON: R = reg(0x4001_1000);
const TARGET: R = reg(0x4001_1004);
const DATA: R = reg(0x4001_1010);
const HCNT: R = reg(0x4001_1014);
const LCNT: R = reg(0x4001_1018);
const MASK: R = reg(0x4001_1030);
const RAW: R = reg(0x4001_1034);
const CLEAR: R = reg(0x4001_1040);
const ENABLE: R = reg(0x4001_106c);
const STATUS: R = reg(0x4001_1070);
const HOLD: R = reg(0x4001_107c);
const ABORT: R = reg(0x4001_1080);
const ENABLED: R = reg(0x4001_109c);
const SPIKE: R = reg(0x4001_10a0);
const STOP: u32 = 1 << 9;
const RESTART: u32 = 1 << 10;
const READ: u32 = 1 << 8;

fn settings(clocks: Clocks) -> Result<[(R, u32); 6], E> {
    let half = clocks.bus_ms.div_ceil(200);
    let spike = clocks.bus_ms.div_ceil(20_000);
    if half < spike + 6 {
        return Err(E::BusStuck);
    }
    Ok([
        (MASK, 0),
        (SPIKE, spike),
        (HCNT, half - spike),
        (LCNT, half),
        (HOLD, 1),
        (CON, 0x63),
    ])
}

fn flags(io: &mut impl Registers) -> Result<u32, E> {
    let raw = io.read(RAW);
    if raw & 0x40 != 0 {
        let why = io.read(ABORT);
        return Err(if why & 0x1000 != 0 {
            E::ArbitrationLost
        } else if why & 1 != 0 {
            E::AddressNack
        } else if why & 8 != 0 {
            E::DataNack
        } else {
            E::BusStuck
        });
    }
    if raw & 0xb != 0 {
        return Err(E::BusStuck);
    }
    Ok(raw)
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Transmit,
    Receive,
    LastByte,
    Finished,
}

/// Bounded I²C0 transfers. Each phase is 1..=255 bytes, budget per wait.
/// On error discard any partial read and explicitly recover before reuse.
pub struct I2c<'a, T> {
    io: &'a mut T,
    clocks: Clocks,
    budget: u32,
    poisoned: bool,
    disable_failed: bool,
}
impl<T> core::fmt::Debug for I2c<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("I2c")
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}

impl<'a, T: Registers> I2c<'a, T> {
    /// Claim an exclusively reserved controller and pins at 100 kHz.
    /// # Errors
    /// Reject a zero budget or failed configuration.
    pub fn new(io: &'a mut T, clocks: Clocks, budget: u32) -> Result<Self, E> {
        if budget == 0 {
            return Err(E::Timeout);
        }
        let mut bus = Self {
            io,
            clocks,
            budget,
            poisoned: true,
            disable_failed: false,
        };
        bus.configure()?;
        bus.poisoned = false;
        Ok(bus)
    }

    /// The last transfer did not observe disable within its polling budget.
    /// Retain this even when the transaction itself failed first.
    #[must_use]
    pub fn disable_failed(&self) -> bool {
        self.disable_failed
    }

    fn configure(&mut self) -> Result<(), E> {
        let config = settings(self.clocks)?;
        let gates = GATE | (1 << 20);
        update(self.io, R::Gate, gates, gates).map_err(|_| E::BusStuck)?;
        self.io.write(R::Reset, GATE);
        self.enable(0)?;
        for (r, v) in config {
            self.io.write(r, v);
            if self.io.read(r) != v {
                return Err(E::BusStuck);
            }
        }
        update(self.io, R::Alt(Port::B), 0xf, 0).map_err(|_| E::BusStuck)
    }
    fn enable(&mut self, value: u32) -> Result<(), E> {
        self.io.write(ENABLE, value);
        if (0..self.budget).any(|_| self.io.read(ENABLED) & 1 == value) {
            Ok(())
        } else {
            Err(E::Timeout)
        }
    }
    fn wait(&mut self, phase: Phase) -> Result<(), E> {
        let (mask, value) = match phase {
            Phase::Idle => (1, 0),
            Phase::Transmit => (2, 2),
            Phase::Receive | Phase::LastByte => (8, 8),
            Phase::Finished => (0xd, 4),
        };
        for _ in 0..self.budget {
            let raw = flags(self.io)?;
            let status = self.io.read(STATUS);
            // Bracket STATUS with error reads. STOP is sticky and must never
            // satisfy a later command if it arrived during an earlier phase.
            let stopped = (raw | flags(self.io)?) & STOP != 0;
            let ready = status & mask == value;
            match phase {
                Phase::Finished if !stopped => continue,
                // A STOP first observed after STATUS can make that empty
                // FIFO snapshot obsolete. Resample within the same budget.
                Phase::LastByte if !ready && raw & STOP == 0 => continue,
                Phase::LastByte if ready => return Ok(()),
                Phase::Finished => {}
                _ if stopped => return Err(E::IncompleteRead),
                _ => {}
            }
            if ready {
                return Ok(());
            }
        }
        Err(E::Timeout)
    }
    fn exchange(&mut self, address: NormalAddress7, tx: &[u8], rx: &mut [u8]) -> Result<(), E> {
        self.io.write(TARGET, u32::from(address.get()));
        if self.io.read(TARGET) != u32::from(address.get()) {
            return Err(E::BusStuck);
        }
        self.io.read(CLEAR);
        self.enable(1)?;
        self.wait(Phase::Idle)?;
        for (i, byte) in tx.iter().enumerate() {
            self.wait(Phase::Transmit)?;
            let end = rx.is_empty() && i + 1 == tx.len();
            self.io
                .write(DATA, u32::from(*byte) | if end { STOP } else { 0 });
        }
        let n = rx.len();
        for (i, byte) in rx.iter_mut().enumerate() {
            self.wait(Phase::Transmit)?;
            let restart = if i == 0 && !tx.is_empty() { RESTART } else { 0 };
            let end = if i + 1 == n { STOP } else { 0 };
            self.io.write(DATA, READ | restart | end);
            self.wait(if end == STOP {
                Phase::LastByte
            } else {
                Phase::Receive
            })?;
            *byte = self.io.read(DATA).to_le_bytes()[0];
        }
        self.wait(Phase::Finished)
    }
    fn transfer(&mut self, address: NormalAddress7, tx: &[u8], rx: &mut [u8]) -> Result<(), E> {
        if self.poisoned {
            return Err(E::RecoveryRequired);
        }
        if (tx.is_empty() && rx.is_empty()) || tx.len() > 255 || rx.len() > 255 {
            return Err(E::InvalidLength);
        }
        self.poisoned = true;
        let result = self.exchange(address, tx, rx);
        let released = self.enable(0);
        self.disable_failed = released.is_err();
        result?;
        released?;
        self.poisoned = false;
        Ok(())
    }
}
impl<T: Registers> Controller for I2c<'_, T> {
    fn write(&mut self, a: NormalAddress7, data: &[u8]) -> Result<(), E> {
        self.transfer(a, data, &mut [])
    }
    fn read(&mut self, a: NormalAddress7, data: &mut [u8]) -> Result<(), E> {
        self.transfer(a, &[], data)
    }
    fn write_read(&mut self, a: NormalAddress7, tx: &[u8], rx: &mut [u8]) -> Result<(), E> {
        if tx.is_empty() || rx.is_empty() {
            return Err(E::InvalidLength);
        }
        self.transfer(a, tx, rx)
    }
    fn recover(&mut self) -> Result<(), E> {
        self.poisoned = true;
        self.configure()?;
        if !(0..self.budget).any(|_| {
            self.io.read(R::Data(Port::B)) & 0x3_0000 == 0x3_0000 && self.io.read(STATUS) & 1 == 0
        }) {
            return Err(E::BusStuck);
        }
        self.poisoned = false;
        Ok(())
    }
}

/// Check the final disable acknowledgement without resubmitting any bus operation.
/// An inaccessible controller is not proof of a successful shutdown.
pub fn disabled(io: &mut impl Registers) -> bool {
    io.read(R::Gate) & GATE != 0 && io.read(ENABLED) & 1 == 0
}
