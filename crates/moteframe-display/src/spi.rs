// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0
// See LICENSE and NOTICE for license and source attribution.

//! Synchronous SPI plus GPIO transports.
use moteframe_core::{DisplayBus, OutputPin, SpiWrite};

/// SPI or control-line failure; preserves the first error if cleanup also fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiError<S, C, D> {
    /// SPI transfer failed.
    Spi(S),
    /// Chip-select operation failed.
    Select(C),
    /// Command/data operation failed.
    DataCommand(D),
}

/// An operation on a guarded panel transport failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardedSpiError<S, C, D> {
    /// First error from this transaction.
    Transfer(SpiError<S, C, D>),
    /// A previous transfer could not release the panel's chip select.
    RecoveryRequired,
}

/// A dedicated SPI bus with independently owned CS and DC output pins.
///
/// Board code must configure mode/frequency and idle CS high before construction.
/// Shared buses require a different `DisplayBus` adapter locking the entire transaction.
#[derive(Debug)]
pub struct SpiPanelBus<S, C, D> {
    spi: S,
    select: C,
    data_command: D,
}
impl<S, C, D> SpiPanelBus<S, C, D> {
    /// Wraps preconfigured hardware. No GPIO is changed during construction.
    #[must_use]
    pub const fn new(spi: S, select: C, data_command: D) -> Self {
        Self {
            spi,
            select,
            data_command,
        }
    }
    /// Releases resources for reconfiguration or recovery without GPIO or SPI access.
    #[must_use]
    pub fn into_parts(self) -> (S, C, D) {
        (self.spi, self.select, self.data_command)
    }
}
impl<S: SpiWrite, C: OutputPin, D: OutputPin> SpiPanelBus<S, C, D> {
    fn command_inner(
        &mut self,
        command: u8,
        data: &[u8],
    ) -> Result<(), <Self as DisplayBus>::Error> {
        self.data_command
            .set_level(false)
            .map_err(SpiError::DataCommand)?;
        self.select.set_level(false).map_err(SpiError::Select)?;
        self.spi.write(&[command]).map_err(SpiError::Spi)?;
        if !data.is_empty() {
            self.data_command
                .set_level(true)
                .map_err(SpiError::DataCommand)?;
            self.spi.write(data).map_err(SpiError::Spi)?;
        }
        Ok(())
    }
    fn pixels_inner(&mut self, data: &[u8]) -> Result<(), <Self as DisplayBus>::Error> {
        self.data_command
            .set_level(true)
            .map_err(SpiError::DataCommand)?;
        self.select.set_level(false).map_err(SpiError::Select)?;
        self.spi.write(data).map_err(SpiError::Spi)
    }
}
impl<S: SpiWrite, C: OutputPin, D: OutputPin> DisplayBus for SpiPanelBus<S, C, D> {
    type Error = SpiError<S::Error, C::Error, D::Error>;
    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), Self::Error> {
        let result = self.command_inner(command, data);
        let cleanup = self.select.set_level(true).map_err(SpiError::Select);
        result.and(cleanup)
    }
    fn pixels(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        let result = self.pixels_inner(data);
        let cleanup = self.select.set_level(true).map_err(SpiError::Select);
        result.and(cleanup)
    }
}

/// Dedicated SPI panel transport that stops after a failed CS release.
///
/// Set idle CS high before construction. After a failed release, reclaim the
/// hardware, restore idle CS and reinitialize the panel before drawing again.
#[derive(Debug)]
pub struct GuardedSpiPanelBus<S, C, D> {
    bus: SpiPanelBus<S, C, D>,
    select_uncertain: bool,
}

impl<S, C, D> GuardedSpiPanelBus<S, C, D> {
    /// Wraps a preconfigured bus and idle select without GPIO or SPI access.
    #[must_use]
    pub const fn new(spi: S, select: C, data_command: D) -> Self {
        Self {
            bus: SpiPanelBus::new(spi, select, data_command),
            select_uncertain: false,
        }
    }

    /// Releases resources for explicit recovery without GPIO or SPI access.
    #[must_use]
    pub fn into_parts(self) -> (S, C, D) {
        self.bus.into_parts()
    }
}

impl<S: SpiWrite, C: OutputPin, D: OutputPin> GuardedSpiPanelBus<S, C, D> {
    fn transaction(
        &mut self,
        operation: impl FnOnce(
            &mut SpiPanelBus<S, C, D>,
        ) -> Result<(), SpiError<S::Error, C::Error, D::Error>>,
    ) -> Result<(), <Self as DisplayBus>::Error> {
        if self.select_uncertain {
            return Err(GuardedSpiError::RecoveryRequired);
        }
        let result = operation(&mut self.bus);
        let cleanup = self.bus.select.set_level(true).map_err(SpiError::Select);
        self.select_uncertain = cleanup.is_err();
        result.and(cleanup).map_err(GuardedSpiError::Transfer)
    }
}

impl<S: SpiWrite, C: OutputPin, D: OutputPin> DisplayBus for GuardedSpiPanelBus<S, C, D> {
    type Error = GuardedSpiError<S::Error, C::Error, D::Error>;

    fn command(&mut self, command: u8, data: &[u8]) -> Result<(), Self::Error> {
        self.transaction(|bus| bus.command_inner(command, data))
    }

    fn pixels(&mut self, data: &[u8]) -> Result<(), Self::Error> {
        self.transaction(|bus| bus.pixels_inner(data))
    }
}
