//! Shared polled transfer and bus-clear state machine.

use moteframe_i2c::{
    NormalAddress7, SpecialAddress7,
    controller::{Controller, ControllerError, SpecialAddressController},
};

#[cfg(test)]
use super::TIMEOUT_US;
use super::{MAX_PHASE_BYTES, TransferBudget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register {
    Status = 0x18,
    Address = 0x1c,
    Data = 0x20,
    Control = 0x24,
    Command = 0x28,
}

const FIFO_EMPTY: u32 = 1;
const FIFO_FULL: u32 = 2;
const ADDRESS_HIT: u32 = 1 << 3;
const ARBITRATION_LOST: u32 = 1 << 4;
const COMPLETE: u32 = 1 << 9;
const ACK: u32 = 1 << 10;
const BUS_BUSY: u32 = 1 << 11;
const BUS_LINES_HIGH: u32 = (1 << 13) | (1 << 14);
const ADDRESS_SENT: u32 = 1 << 15;
const EVENTS: u32 = ADDRESS_HIT | COMPLETE | ADDRESS_SENT | (0xf << 5);

const START_ADDRESS_DATA: u32 = (1 << 12) | (1 << 11) | (1 << 10);
const STOP: u32 = 1 << 9;
const RECEIVE: u32 = 1 << 8;
const TRANSACTION: u32 = 1;
const RESET_FIFO: u32 = 4;
pub const RESET: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Scl = 1,
    Sda = 2,
}

pub trait Bus {
    fn read(&mut self, register: Register) -> u32;
    fn write(&mut self, register: Register, value: u32);
    fn now_us(&mut self) -> u32;
    fn select_gpio(&mut self) -> Result<(), ControllerError>;
    fn select_controller(&mut self);
    fn high(&mut self, line: Line) -> bool;
    fn pull_low(&mut self, line: Line, low: bool);
}

/// Synchronous master with one recovery state per controller.
pub struct Engine<B> {
    bus: B,
    transfer_budget: TransferBudget,
    recovery_required: bool,
    nack_release_error: Option<ControllerError>,
}

impl<B> core::fmt::Debug for Engine<B> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("I2c")
            .field("recovery_required", &self.recovery_required)
            .finish_non_exhaustive()
    }
}

struct Budget {
    start: u32,
    timeout_us: u32,
    polls_left: u32,
}

impl Budget {
    fn new(bus: &mut impl Bus, limits: TransferBudget) -> Self {
        Self {
            start: bus.now_us(),
            timeout_us: limits.timeout_us,
            polls_left: limits.polls,
        }
    }

    fn tick(&mut self, bus: &mut impl Bus) -> Result<u32, ControllerError> {
        if self.polls_left == 0 {
            return Err(ControllerError::Timeout);
        }
        self.polls_left -= 1;
        let now = bus.now_us();
        if now.wrapping_sub(self.start) >= self.timeout_us {
            return Err(ControllerError::Timeout);
        }
        Ok(now)
    }

    fn settle(&mut self, bus: &mut impl Bus) -> Result<(), ControllerError> {
        let start = self.tick(bus)?;
        while self.tick(bus)?.wrapping_sub(start) < 5 {}
        Ok(())
    }
}

enum Phase<'a> {
    Write(&'a [u8]),
    Read(&'a mut [u8]),
}

impl<B: Bus> Engine<B> {
    pub(super) fn from_bus(mut bus: B) -> Self {
        let recovery_required = bus.select_gpio().is_err();
        if !recovery_required {
            bus.write(Register::Command, RESET);
            bus.select_controller();
        }
        Self {
            bus,
            transfer_budget: TransferBudget::DEFAULT,
            recovery_required,
            nack_release_error: None,
        }
    }

    /// Apply the selected budget to subsequent transactions. This does not
    /// clear a recovery requirement or shorten explicit bus recovery.
    pub fn set_transfer_budget(&mut self, budget: TransferBudget) {
        self.transfer_budget = budget;
    }

    /// Attempt to clear the bus and re-enable the controller within one
    /// deadline and poll budget. Schedule the fixed GPIO and reset cleanup
    /// alongside these waits when sharing time with radio activity.
    ///
    /// # Errors
    /// A failed attempt blocks transfers until recovery succeeds. The driver
    /// leaves the pins released when the GPIO mux can be claimed and retains
    /// any earlier NACK release error.
    pub fn recover_with_budget(&mut self, limits: TransferBudget) -> Result<(), ControllerError> {
        let mut budget = Budget::new(&mut self.bus, limits);
        self.abort()?;
        if let Err(error) = self.clear_bus(&mut budget) {
            let _ = self.bus.select_gpio();
            return Err(error);
        }
        self.bus.select_controller();
        if let Err(error) = self.wait_idle(&mut budget) {
            let _ = self.abort();
            return Err(error);
        }
        self.recovery_required = false;
        self.nack_release_error = None;
        Ok(())
    }

    /// True when the pin handoff or a transfer failed and recovery is required.
    pub fn needs_recovery(&self) -> bool {
        self.recovery_required
    }

    /// Error encountered while releasing the bus after a NACK, retained until
    /// successful explicit recovery. The transfer itself returns the original NACK.
    pub fn nack_release_error(&self) -> Option<ControllerError> {
        self.nack_release_error
    }

    fn status(&mut self, budget: &mut Budget) -> Result<u32, ControllerError> {
        budget.tick(&mut self.bus)?;
        let status = self.bus.read(Register::Status);
        if status & ARBITRATION_LOST != 0 {
            return Err(ControllerError::ArbitrationLost);
        }
        Ok(status)
    }

    fn wait_status(&mut self, budget: &mut Budget, mask: u32) -> Result<u32, ControllerError> {
        loop {
            let status = self.status(budget)?;
            if status & mask != 0 {
                return Ok(status);
            }
        }
    }

    fn wait_idle(&mut self, budget: &mut Budget) -> Result<(), ControllerError> {
        loop {
            if self.status(budget)? & (BUS_BUSY | BUS_LINES_HIGH) == BUS_LINES_HIGH {
                return Ok(());
            }
        }
    }

    fn abort(&mut self) -> Result<(), ControllerError> {
        self.recovery_required = true;
        self.bus.write(Register::Command, RESET);
        self.bus.select_gpio()
    }

    fn transfer(
        &mut self,
        address: u8,
        first: Phase<'_>,
        read_after_write: Option<&mut [u8]>,
    ) -> Result<(), ControllerError> {
        let valid = |len| (1..=MAX_PHASE_BYTES).contains(&len);
        let first_len = match &first {
            Phase::Write(bytes) => bytes.len(),
            Phase::Read(bytes) => bytes.len(),
        };
        if !valid(first_len)
            || read_after_write
                .as_ref()
                .is_some_and(|bytes| !valid(bytes.len()))
        {
            return Err(ControllerError::InvalidLength);
        }
        if self.recovery_required {
            return Err(ControllerError::RecoveryRequired);
        }
        let mut budget = Budget::new(&mut self.bus, self.transfer_budget);
        let result = self.transact(address, first, read_after_write, &mut budget);
        if matches!(
            result,
            Err(ControllerError::Timeout
                | ControllerError::ArbitrationLost
                | ControllerError::IncompleteRead)
        ) {
            let _ = self.abort(); // Preserve the original transfer error.
        }
        result
    }

    fn transact(
        &mut self,
        address: u8,
        first: Phase<'_>,
        read_after_write: Option<&mut [u8]>,
        budget: &mut Budget,
    ) -> Result<(), ControllerError> {
        self.wait_idle(budget)?;
        self.bus.write(Register::Command, RESET_FIFO);
        self.bus.write(Register::Address, u32::from(address));
        self.run_phase(first, read_after_write.is_none(), budget)?;
        if let Some(read) = read_after_write {
            self.run_phase(Phase::Read(read), true, budget)?;
        }
        self.wait_idle(budget)
    }

    fn run_phase(
        &mut self,
        phase: Phase<'_>,
        stop: bool,
        budget: &mut Budget,
    ) -> Result<(), ControllerError> {
        let (direction, length) = match &phase {
            Phase::Write(data) => (0, data.len()),
            Phase::Read(data) => (RECEIVE, data.len()),
        };
        // SDK v0.3.6 places the length and residual byte count in bits 31:16.
        let control = START_ADDRESS_DATA | direction | ((length as u32) << 16);
        self.bus.write(Register::Status, EVENTS);
        self.bus
            .write(Register::Control, control | if stop { STOP } else { 0 });
        self.bus.write(Register::Command, TRANSACTION);

        let status = self.wait_status(budget, ADDRESS_SENT)?;
        if status & ADDRESS_HIT == 0 {
            return self.end_nack(stop, budget, ControllerError::AddressNack);
        }
        self.bus.write(Register::Status, ADDRESS_SENT | ADDRESS_HIT);

        match phase {
            Phase::Write(data) => self.send(data, stop, budget),
            Phase::Read(data) => self.receive(data, budget),
        }
    }

    fn send(
        &mut self,
        data: &[u8],
        stop: bool,
        budget: &mut Budget,
    ) -> Result<(), ControllerError> {
        for &byte in data {
            loop {
                let status = self.status(budget)?;
                if status & COMPLETE != 0 {
                    return self.end_nack(stop, budget, ControllerError::DataNack);
                }
                if status & FIFO_FULL == 0 {
                    self.bus.write(Register::Data, u32::from(byte));
                    break;
                }
            }
        }
        let status = self.wait_status(budget, COMPLETE)?;
        if status & ACK == 0 || self.bus.read(Register::Control) >> 16 != 0 {
            return self.end_nack(stop, budget, ControllerError::DataNack);
        }
        Ok(())
    }

    fn receive(&mut self, data: &mut [u8], budget: &mut Budget) -> Result<(), ControllerError> {
        for byte in data {
            loop {
                let status = self.status(budget)?;
                if status & FIFO_EMPTY == 0 {
                    *byte = self.bus.read(Register::Data) as u8;
                    break;
                }
                if status & COMPLETE != 0 {
                    return Err(ControllerError::IncompleteRead);
                }
            }
        }
        let status = self.wait_status(budget, COMPLETE)?;
        if status & FIFO_EMPTY == 0 || self.bus.read(Register::Control) >> 16 != 0 {
            return Err(ControllerError::IncompleteRead);
        }
        Ok(())
    }

    fn end_nack(
        &mut self,
        stop: bool,
        budget: &mut Budget,
        error: ControllerError,
    ) -> Result<(), ControllerError> {
        if !stop {
            self.bus.write(Register::Status, EVENTS);
            self.bus.write(Register::Control, STOP);
            self.bus.write(Register::Command, TRANSACTION);
        }
        // SDK v0.3.6 uses bus idle after a STOP-only command. The controller
        // need not report a full START-to-STOP completion for that command.
        if let Err(release_error) = self.wait_idle(budget) {
            self.nack_release_error = Some(release_error);
            let _ = self.abort();
        }
        Err(error)
    }

    fn wait_scl(&mut self, budget: &mut Budget) -> Result<(), ControllerError> {
        loop {
            budget
                .tick(&mut self.bus)
                .map_err(|_| ControllerError::BusStuck)?;
            if self.bus.high(Line::Scl) {
                return Ok(());
            }
        }
    }

    fn clear_bus(&mut self, budget: &mut Budget) -> Result<(), ControllerError> {
        self.wait_scl(budget)?;
        if self.bus.high(Line::Sda) {
            return Ok(());
        }
        for _ in 0..9 {
            self.bus.pull_low(Line::Scl, true);
            budget.settle(&mut self.bus)?;
            self.bus.pull_low(Line::Scl, false);
            self.wait_scl(budget)?;
            budget.settle(&mut self.bus)?;
            if self.bus.high(Line::Sda) {
                // Set up STOP with SCL low so pulling SDA down cannot make START.
                self.bus.pull_low(Line::Scl, true);
                budget.settle(&mut self.bus)?;
                self.bus.pull_low(Line::Sda, true);
                budget.settle(&mut self.bus)?;
                self.bus.pull_low(Line::Scl, false);
                self.wait_scl(budget)?;
                budget.settle(&mut self.bus)?;
                self.bus.pull_low(Line::Sda, false);
                budget.settle(&mut self.bus)?;
                return if self.bus.high(Line::Sda) && self.bus.high(Line::Scl) {
                    Ok(())
                } else {
                    Err(ControllerError::BusStuck)
                };
            }
        }
        Err(ControllerError::BusStuck)
    }
}

impl<B: Bus> Controller for Engine<B> {
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Write(data), None)
    }

    fn read(&mut self, address: NormalAddress7, data: &mut [u8]) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Read(data), None)
    }

    fn write_read(
        &mut self,
        address: NormalAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Write(write), Some(read))
    }

    fn recover(&mut self) -> Result<(), ControllerError> {
        self.recover_with_budget(TransferBudget::DEFAULT)
    }
}

impl<B: Bus> SpecialAddressController for Engine<B> {
    fn write_special(
        &mut self,
        address: SpecialAddress7,
        data: &[u8],
    ) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Write(data), None)
    }

    fn read_special(
        &mut self,
        address: SpecialAddress7,
        data: &mut [u8],
    ) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Read(data), None)
    }

    fn write_read_special(
        &mut self,
        address: SpecialAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError> {
        self.transfer(address.get(), Phase::Write(write), Some(read))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
