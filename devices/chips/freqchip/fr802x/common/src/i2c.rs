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
//! Each transfer phase accepts 1–256 bytes. Transactions and recovery use a
//! shared 60 ms deadline by default, with a finite poll limit. A caller can
//! bound each transfer and each explicit recovery independently.

use core::num::NonZeroU32;

#[cfg(any(test, target_arch = "arm"))]
mod engine;
#[cfg(any(test, target_arch = "arm"))]
mod hardware;

/// Maximum payload bytes in each phase of a transaction.
pub const MAX_PHASE_BYTES: usize = 256;

/// Shared hardware-counter budget for a complete transfer or recovery.
pub const TIMEOUT_US: u32 = 60_000;

const MAX_TRANSFER_POLLS: u32 = 1_000_000;

/// Bounded waits for one transaction or one explicit recovery attempt.
///
/// A combined write and read, including bus entry and STOP, uses one budget.
/// The same limits can be passed explicitly to a single recovery. The
/// transaction budget setting and the default recovery remain independent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransferBudget {
    timeout_us: u32,
    polls: u32,
}

impl TransferBudget {
    /// Select a shorter time limit or a smaller poll allowance. Values above
    /// the default bounds are clamped to 60 ms and one million polls.
    #[must_use]
    pub const fn new(timeout_us: NonZeroU32, polls: NonZeroU32) -> Self {
        let time = timeout_us.get();
        let count = polls.get();
        Self {
            timeout_us: if time < TIMEOUT_US { time } else { TIMEOUT_US },
            polls: if count < MAX_TRANSFER_POLLS {
                count
            } else {
                MAX_TRANSFER_POLLS
            },
        }
    }

    const DEFAULT: Self = Self {
        timeout_us: TIMEOUT_US,
        polls: MAX_TRANSFER_POLLS,
    };
}

impl Default for TransferBudget {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(target_arch = "arm")]
pub use hardware::{I2c0Pa0Pa1, I2c0Pb0Pb1, I2c0Pins, I2c1Pb2Pb3};
