//! FR802x polled I²C masters with bounded transfers and open-drain recovery.
//!
//! Each master needs exclusive ownership of its peripheral, pad mux and wires.
//! Use external pull-ups at a supported voltage and disable other functions
//! of the selected pads (including USB). Keep the 24 MHz peripheral clock and
//! microsecond counter running. Register the critical-section backend and
//! serialize other shared register writers with the same critical section.
//! Initialization releases the output locks on the selected pins only. If a lock
//! persists, the master requires recovery and transfers return RecoveryRequired.
//! A timeout, arbitration loss or incomplete read requires explicit recovery.
//! If releasing the bus after a NACK fails, the transfer returns the NACK.
//! `nack_release_error()` retains the release error until recovery succeeds.
//! Each transfer phase accepts 1–256 bytes; a transaction or recovery has a
//! shared 60 ms deadline and a finite poll limit if the counter stops.

#[cfg(any(test, target_arch = "arm"))]
mod engine;
#[cfg(any(test, target_arch = "arm"))]
mod hardware;

/// Maximum payload bytes in each phase of a transaction.
pub const MAX_PHASE_BYTES: usize = 256;

/// Shared hardware-counter budget for a complete transfer or recovery.
pub const TIMEOUT_US: u32 = 60_000;

#[cfg(target_arch = "arm")]
pub use hardware::{I2c0Pa0Pa1, I2c0Pb0Pb1, I2c0Pins, I2c1Pb2Pb3};
