// Copyright 2026 MoteFrame contributors
// SPDX-License-Identifier: Apache-2.0

//! Synchronous I²C transactions backed by a device controller.

use crate::NormalAddress7;

/// Hardware transaction or bus recovery failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControllerError {
    /// A phase had a zero length or exceeded the backend's transfer limit.
    InvalidLength,
    /// The target did not acknowledge its address.
    AddressNack,
    /// The target did not acknowledge a transmitted data byte.
    DataNack,
    /// The controller lost arbitration.
    ArbitrationLost,
    /// The operation exceeded its wait budget.
    Timeout,
    /// The controller ended a read before receiving the requested bytes.
    IncompleteRead,
    /// The bus could not be released during recovery.
    BusStuck,
    /// The backend must recover successfully before another transfer.
    RecoveryRequired,
}

/// Single-controller access using ordinary 7-bit target addresses.
///
/// Implementations document their transfer limits and wait budgets. They must
/// reject invalid lengths before starting a transaction and must not replay
/// failed writes. A failed transfer may have partially changed the target or
/// the receive buffer. Callers must use the receive buffer only on success.
pub trait Controller {
    /// Sends a nonempty payload, ending with STOP.
    ///
    /// # Errors
    /// Returns an error if the operation or bus release fails.
    fn write(&mut self, address: NormalAddress7, data: &[u8]) -> Result<(), ControllerError>;

    /// Fills a nonempty buffer, ending with STOP.
    ///
    /// # Errors
    /// Returns an error if the operation or bus release fails.
    fn read(&mut self, address: NormalAddress7, data: &mut [u8]) -> Result<(), ControllerError>;

    /// Writes a nonempty prefix, then reads into a nonempty buffer using a
    /// repeated START and a single final STOP.
    ///
    /// # Errors
    /// Returns an error if the operation or bus release fails.
    fn write_read(
        &mut self,
        address: NormalAddress7,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), ControllerError>;

    /// Attempts to release the bus and restore normal transfers.
    ///
    /// Call only when this controller has exclusive access to the bus.
    ///
    /// # Errors
    /// Returns an error if the backend cannot restore the bus within its budget.
    fn recover(&mut self) -> Result<(), ControllerError>;
}
