//! FR8029DP QSPI1 software-triggered transactions through the register bus.
use super::{Action, CAPACITY, Controller, WORD};
use core::fmt;

// FreqChip FR802x reference manual v1.5 §2.3, SDK v0.3.6 fr802x.h,
// system_fr802x.h and driver_qspi.h. These are the PSRAM QSPI1 registers.
const CLOCK: usize = 0xe005_3010;
const CLOCK_GATE: usize = 0xe005_3014;
const QSPI1_CLOCK_GATE: u32 = 1 << 8;
const QSPI1_CLOCK_SELECT: u32 = 0b11 << 3;
const QSPI1_CLOCK_DIV: u32 = 0b1111 << 12;
const BASE: usize = 0xe00a_c000;
const CONFIG: usize = BASE;
const READ_CONFIG: usize = BASE + 0x04;
const WRITE_CONFIG: usize = BASE + 0x08;
const CS_TIMING: usize = BASE + 0x0c;
const READ_CAPTURE: usize = BASE + 0x10;
const STATUS: usize = BASE + 0x40;
const IRQ_MASK: usize = BASE + 0x44;
const COMMAND: usize = BASE + 0x90;
const ADDRESS: usize = BASE + 0x94;
const READ_DATA: usize = BASE + 0xa0;
const WRITE_DATA: usize = BASE + 0xa8;

const ENABLE: u32 = 1;
const BUS_IDLE: u32 = 1 << 31;
const STIG_BUSY_OR_START: u32 = 0b11;
// Mode, underflow, indirect failure, write protect, illegal AHB, overflow,
// and poll-expired status. Completion flags and FIFO levels aren't errors.
const FAULT_FLAGS: u32 = 0x20bb;
const START: u32 = 1;
const QPI_PHASES: u32 = (2 << 8) | (2 << 12) | (2 << 16);
const WRITE_QPI: u32 = (2 << 12) | (2 << 16) | (1 << 8);
const DUMMY_CYCLES: u32 = 6;
const ADDRESS_3_BYTES: u32 = (2 << 16) | (1 << 19);
const STIG_READ: u32 = 1 << 23;
const STIG_WRITE: u32 = 1 << 15;
const READ_OPCODE: u32 = 0xeb;
const WRITE_OPCODE: u32 = 0x38;
const RESET_RECOVERY_US: u64 = 3;

/// Register-level PSRAM access errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HardwareError {
    /// The clock is gated, a transaction is active, or a read result is unavailable.
    Unavailable,
    /// The requested QSPI1 gate, source or divider did not read back.
    Clock,
    /// The transfer length, address, or capture tap is outside its hardware range.
    InvalidAccess,
    /// Relevant QSPI1 fault bits observed before the controller became idle.
    Fault(u32),
}

/// Private register transport selected by the chip backend.
pub trait Port {
    fn now(&self) -> u64;
    fn read(&self, addr: usize) -> u32;
    fn write(&mut self, addr: usize, value: u32);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResetGuard {
    Ready,
    AwaitCompletion,
    Until(u64),
}

/// Exclusive QSPI1 transaction owner.
pub struct Bus<P> {
    port: P,
    reset: ResetGuard,
    read_pending: bool,
}

impl<P> fmt::Debug for Bus<P> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Qspi1")
            .field("reset", &self.reset)
            .field("read_pending", &self.read_pending)
            .finish_non_exhaustive()
    }
}

impl<P> Bus<P> {
    fn new(port: P) -> Self {
        Self {
            port,
            reset: ResetGuard::Ready,
            read_pending: false,
        }
    }
}

impl<P: Port> Bus<P> {
    fn clock(&mut self, enabled: bool) -> Result<(), HardwareError> {
        let gate = self.port.read(CLOCK_GATE);
        let bit = if enabled { QSPI1_CLOCK_GATE } else { 0 };
        self.port
            .write(CLOCK_GATE, (gate & !QSPI1_CLOCK_GATE) | bit);
        // The system gate register remains accessible even when QSPI1 stops.
        if self.port.read(CLOCK_GATE) & QSPI1_CLOCK_GATE != bit {
            return Err(HardwareError::Clock);
        }
        Ok(())
    }

    fn command(&mut self, value: u32) {
        self.port.write(COMMAND, value);
        self.port.write(COMMAND, value | START);
    }

    fn ready(&mut self) -> Result<(), HardwareError> {
        if self.idle()? {
            Ok(())
        } else {
            Err(HardwareError::Unavailable)
        }
    }

    fn prepare_cold(&mut self) -> Result<(), HardwareError> {
        // Select the 24 MHz clock with no system divider, then use the
        // peripheral's divide-by-two value. Other peripheral clocks are untouched.
        self.clock(false)?;
        let rate_mask = QSPI1_CLOCK_SELECT | QSPI1_CLOCK_DIV;
        self.port.write(CLOCK, self.port.read(CLOCK) & !rate_mask);
        if self.port.read(CLOCK) & rate_mask != 0 {
            return Err(HardwareError::Clock);
        }
        self.clock(true)?;
        self.port.write(CONFIG, 0);
        self.port.write(IRQ_MASK, 0);
        self.port.write(CS_TIMING, (2 << 24) | (2 << 8) | 2);
        self.port.write(READ_CONFIG, QPI_PHASES);
        self.port.write(CONFIG, ENABLE);
        // A quad exit uses two serial clocks, too short for a legacy SPI opcode.
        // If the device remained in QPI mode after a timeout, this restores SPI.
        self.command(0xf5 << 24);
        Ok(())
    }

    fn configure_access(&mut self) {
        self.port.write(CONFIG, 0);
        self.port
            .write(READ_CONFIG, READ_OPCODE | QPI_PHASES | (DUMMY_CYCLES << 24));
        self.port.write(WRITE_CONFIG, WRITE_OPCODE | WRITE_QPI);
        self.port.write(READ_CAPTURE, 1 | (3 << 1));
        self.port.write(CONFIG, ENABLE);
    }

    fn set_address(&mut self, offset: usize, len: usize) -> Result<u32, HardwareError> {
        if !(1..=WORD).contains(&len) || offset > CAPACITY - len || offset % WORD + len > WORD {
            return Err(HardwareError::InvalidAccess);
        }
        self.ready()?;
        let address = u32::try_from(offset).map_err(|_| HardwareError::InvalidAccess)?;
        let count = u32::try_from(len - 1).map_err(|_| HardwareError::InvalidAccess)?;
        self.port.write(ADDRESS, address);
        Ok(count)
    }
}

impl<P: Port> Controller for Bus<P> {
    type Error = HardwareError;

    fn now(&self) -> u64 {
        self.port.now()
    }

    fn idle(&mut self) -> Result<bool, Self::Error> {
        if self.port.read(CLOCK_GATE) & QSPI1_CLOCK_GATE == 0 {
            return Err(HardwareError::Unavailable);
        }
        if self.port.read(CONFIG) & BUS_IDLE == 0
            || self.port.read(COMMAND) & STIG_BUSY_OR_START != 0
        {
            return Ok(false);
        }
        let faults = self.port.read(STATUS) & FAULT_FLAGS;
        if faults != 0 {
            self.port.write(STATUS, faults);
            self.read_pending = false;
            return Err(HardwareError::Fault(faults));
        }
        match self.reset {
            ResetGuard::Ready => Ok(true),
            ResetGuard::AwaitCompletion => {
                self.reset = ResetGuard::Until(self.now().saturating_add(RESET_RECOVERY_US));
                Ok(false)
            }
            ResetGuard::Until(until) if self.now() < until => Ok(false),
            ResetGuard::Until(_) => {
                self.reset = ResetGuard::Ready;
                Ok(true)
            }
        }
    }

    fn issue(&mut self, action: Action) -> Result<(), Self::Error> {
        if action == Action::EnableClock {
            self.clock(true)?;
            self.read_pending = false;
            return Ok(());
        }
        self.ready()?;
        self.read_pending = false;
        match action {
            Action::EnableClock => {}
            Action::PrepareCold => self.prepare_cold()?,
            Action::ResetEnable => {
                self.port.write(READ_CONFIG, 0);
                self.command(0x66 << 24);
            }
            Action::Reset => {
                self.command(0x99 << 24);
                self.reset = ResetGuard::AwaitCompletion;
            }
            Action::EnterQuad => self.command(0x35 << 24),
            Action::ConfigureAccess => self.configure_access(),
            Action::SetReadDelay(tap) if tap < 16 => {
                self.port.write(READ_CAPTURE, 1 | (u32::from(tap) << 1));
            }
            Action::SetReadDelay(_) => return Err(HardwareError::InvalidAccess),
            Action::GateClock => self.clock(false)?,
        }
        Ok(())
    }

    fn begin_read(&mut self, offset: usize, len: usize) -> Result<(), Self::Error> {
        let count = self.set_address(offset, len)?;
        self.command(
            (READ_OPCODE << 24) | STIG_READ | (count << 20) | ADDRESS_3_BYTES | (DUMMY_CYCLES << 7),
        );
        self.read_pending = true;
        Ok(())
    }

    fn read_result(&mut self) -> Result<[u8; WORD], Self::Error> {
        if !self.read_pending {
            return Err(HardwareError::Unavailable);
        }
        self.ready()?;
        self.read_pending = false;
        Ok(self.port.read(READ_DATA).to_le_bytes())
    }

    fn write(&mut self, offset: usize, input: &[u8]) -> Result<(), Self::Error> {
        let count = self.set_address(offset, input.len())?;
        let mut word = [0; WORD];
        word[..input.len()].copy_from_slice(input);
        self.port.write(WRITE_DATA, u32::from_le_bytes(word));
        self.command((WRITE_OPCODE << 24) | ADDRESS_3_BYTES | STIG_WRITE | (count << 12));
        self.read_pending = false;
        Ok(())
    }
}

/// Real FR8029DP ARM QSPI1 PSRAM backend. The timer returns monotonic microseconds.
#[cfg(target_arch = "arm")]
pub type Hardware<F> = Bus<Mmio<F>>;

/// Register transport for the exclusively claimed FR8029DP PSRAM controller.
#[cfg(target_arch = "arm")]
pub struct Mmio<F>(F);

#[cfg(target_arch = "arm")]
impl<F> fmt::Debug for Mmio<F> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Mmio").finish_non_exhaustive()
    }
}

#[cfg(target_arch = "arm")]
impl<F: Fn() -> u64> Hardware<F> {
    /// Take exclusive ownership of the controller for initial board qualification.
    /// No registers are accessed until a PSRAM operation starts.
    ///
    /// # Safety
    ///
    /// Use only on FR8029DP with a powered, routed QPI PSRAM compatible with the
    /// SDK v0.3.6 command profile. The board must satisfy the device's power-on
    /// settling time before use and keep that rail valid while accessing the bus.
    /// The caller owns QSPI1 and serializes the clock-register writes against
    /// all other users, including interrupt handlers. No DMA, mapped access, or
    /// debugger accesses may bypass this owner. The timer must continue to provide
    /// an independent microsecond clock while the PSRAM peripheral clock is gated.
    #[must_use]
    pub unsafe fn claim(now_micros: F) -> Self {
        Self::new(Mmio(now_micros))
    }
}

#[cfg(target_arch = "arm")]
impl<F: Fn() -> u64> Port for Mmio<F> {
    fn now(&self) -> u64 {
        (self.0)()
    }

    fn read(&self, addr: usize) -> u32 {
        // SAFETY: The claim contract covers the aligned FR8029DP register bank.
        unsafe { (addr as *const u32).read_volatile() }
    }

    fn write(&mut self, addr: usize, value: u32) {
        // SAFETY: The caller exclusively owns these controller and clock writes.
        unsafe { (addr as *mut u32).write_volatile(value) }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::cell::{Cell, RefCell};
    use std::{collections::BTreeMap, vec::Vec};

    #[derive(Default)]
    struct Model {
        registers: RefCell<BTreeMap<usize, u32>>,
        writes: Vec<(usize, u32)>,
        ticks: Cell<u64>,
        refuse_gate_state: Option<bool>,
        refuse_rate: bool,
    }

    impl Model {
        fn put(&self, addr: usize, value: u32) {
            self.registers.borrow_mut().insert(addr, value);
        }
    }

    impl Port for Model {
        fn now(&self) -> u64 {
            self.ticks.get()
        }

        fn read(&self, addr: usize) -> u32 {
            self.registers.borrow().get(&addr).copied().unwrap_or(0)
        }

        fn write(&mut self, addr: usize, value: u32) {
            self.writes.push((addr, value));
            match addr {
                CLOCK_GATE if self.refuse_gate_state == Some(value & QSPI1_CLOCK_GATE != 0) => {}
                CLOCK if self.refuse_rate => {}
                0xe00a_c000 => self.put(addr, value | (1 << 31)),
                0xe00a_c090 => self.put(addr, value & !3),
                0xe00a_c040 => self.put(addr, self.read(addr) & !value),
                _ => self.put(addr, value),
            }
        }
    }

    fn ready_bus() -> Bus<Model> {
        let port = Model::default();
        port.put(0xe005_3014, 0x88);
        port.put(0xe005_3010, 0xefdc);
        port.put(0xe00a_c000, 1 << 31);
        Bus::new(port)
    }

    #[test]
    fn recovers_wire_mode_and_observes_reset_quiet_time() {
        let mut bus = ready_bus();
        assert_eq!(bus.issue(Action::EnableClock), Ok(()));
        assert_eq!(bus.port.read(0xe005_3014), 0x188);
        assert_eq!(bus.issue(Action::PrepareCold), Ok(()));
        assert_eq!(bus.port.read(0xe005_3010), 0x0fc4);
        assert_eq!(bus.port.read(0xe00a_c004) & 0x300, 0x200);
        assert_eq!(bus.issue(Action::ResetEnable), Ok(()));
        assert_eq!(bus.port.read(0xe00a_c004) & 0x300, 0);
        assert_eq!(bus.issue(Action::Reset), Ok(()));
        assert_eq!(bus.idle(), Ok(false));
        bus.port.ticks.set(3);
        assert_eq!(bus.idle(), Ok(true));
        assert_eq!(bus.issue(Action::EnterQuad), Ok(()));
        assert_eq!(bus.issue(Action::ConfigureAccess), Ok(()));
        let opcodes: Vec<_> = bus
            .port
            .writes
            .iter()
            .filter_map(|&(addr, value)| {
                (addr == 0xe00a_c090 && value & 1 != 0).then_some(value >> 24)
            })
            .collect();
        assert_eq!(opcodes, [0xf5, 0x66, 0x99, 0x35]);
    }

    #[test]
    fn writes_payload_by_value_and_reads_only_the_idle_stig_result() {
        let mut bus = ready_bus();
        assert_eq!(bus.issue(Action::EnableClock), Ok(()));
        assert_eq!(bus.issue(Action::ConfigureAccess), Ok(()));
        assert_eq!(bus.write(CAPACITY - 3, &[2, 3, 4]), Ok(()));
        assert_eq!(bus.port.read(0xe00a_c0a8), 0x0004_0302);
        assert_eq!(bus.port.read(0xe00a_c094), 0x001f_fffd);
        assert_eq!(bus.port.read(0xe00a_c090), 0x380a_a000);
        assert_eq!(
            bus.begin_read(CAPACITY - 1, 2),
            Err(HardwareError::InvalidAccess)
        );
        assert_eq!(bus.begin_read(4, 4), Ok(()));
        assert_eq!(bus.port.read(0xe00a_c090), 0xebb2_0300 | (1 << 19));
        bus.port.put(0xe00a_c090, 2);
        assert_eq!(bus.read_result(), Err(HardwareError::Unavailable));
        bus.port.put(0xe00a_c090, 0);
        bus.port.put(0xe00a_c0a0, 0x0807_0605);
        assert_eq!(bus.read_result(), Ok([5, 6, 7, 8]));
        assert_eq!(bus.read_result(), Err(HardwareError::Unavailable));
    }

    #[test]
    fn reports_bus_fault_once_and_requires_new_read_before_data_is_available() {
        let mut bus = ready_bus();
        assert_eq!(bus.issue(Action::EnableClock), Ok(()));
        assert_eq!(bus.issue(Action::ConfigureAccess), Ok(()));
        assert_eq!(bus.begin_read(4, 4), Ok(()));
        bus.port.put(0xe00a_c040, 0x2020);
        assert_eq!(bus.idle(), Err(HardwareError::Fault(0x2020)));
        assert_eq!(bus.read_result(), Err(HardwareError::Unavailable));
        assert_eq!(bus.idle(), Ok(true));
        assert_eq!(bus.issue(Action::GateClock), Ok(()));
        assert_eq!(bus.port.read(0xe005_3014), 0x88);
        assert_eq!(bus.idle(), Err(HardwareError::Unavailable));
    }

    #[test]
    fn rejects_a_sleep_gate_write_that_leaves_qspi1_running() {
        let mut bus = ready_bus();
        bus.port.refuse_gate_state = Some(true);
        assert_eq!(bus.issue(Action::EnableClock), Err(HardwareError::Clock));
        assert_eq!(bus.port.read(CLOCK_GATE), 0x88);

        bus.port.refuse_gate_state = None;
        assert_eq!(bus.issue(Action::EnableClock), Ok(()));
        bus.port.refuse_gate_state = Some(false);
        assert_eq!(bus.issue(Action::GateClock), Err(HardwareError::Clock));
        assert_eq!(bus.port.read(CLOCK_GATE), 0x188);

        bus.port.refuse_gate_state = None;
        assert_eq!(bus.issue(Action::GateClock), Ok(()));
        assert_eq!(bus.port.read(CLOCK_GATE), 0x88);
    }

    #[test]
    fn cold_configuration_stops_at_the_first_unconfirmed_clock_change() {
        for (blocked_gate, blocked_rate, expected_writes) in [
            (Some(false), false, &[CLOCK_GATE][..]),
            (None, true, &[CLOCK_GATE, CLOCK][..]),
            (Some(true), false, &[CLOCK_GATE, CLOCK, CLOCK_GATE][..]),
        ] {
            let mut bus = ready_bus();
            assert_eq!(bus.issue(Action::EnableClock), Ok(()));
            bus.port.writes.clear();
            bus.port.refuse_gate_state = blocked_gate;
            bus.port.refuse_rate = blocked_rate;
            assert_eq!(bus.issue(Action::PrepareCold), Err(HardwareError::Clock));
            let writes: Vec<_> = bus.port.writes.iter().map(|&(addr, _)| addr).collect();
            assert_eq!(writes, expected_writes);

            bus.port.refuse_gate_state = None;
            bus.port.refuse_rate = false;
            assert_eq!(bus.issue(Action::EnableClock), Ok(()));
            assert_eq!(bus.issue(Action::PrepareCold), Ok(()));
            assert_eq!(bus.port.read(CLOCK_GATE), 0x188);
        }
    }
}
