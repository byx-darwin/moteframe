//! Worst-case service blackout from the last serviced instant. Inputs are
//! explicit assumptions. No clocks, IRQ masks or scheduler state are changed.
use super::Kind;

/// Each TX must be drained with producers paused. RX has no flow control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uart {
    /// Peer paused, with in-flight bytes accounted for.
    Quiescent,
    /// Continuous 8N1. Count a character already in flight at entry.
    Receiving {
        /// Upper bound in bits per second, including tolerance.
        baud: u32,
        /// Unused hardware FIFO entries, excluding reserved headroom.
        free: u8,
    },
}

/// A pending bit per pin can represent at most one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Source gated and pending events drained.
    Quiescent,
    /// Active source with known lower bound between selected edges.
    Live {
        /// Minimum spacing in microseconds.
        spacing_us: u32,
        /// A pending edge already occupies the latch.
        pending: bool,
    },
}

/// Synthetic bounds in microseconds. Zero means unknown and fails closed.
/// Separately account for each command including the last readback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Entire execution closure independent of same-die XIP, including
    /// vectors, literals, handlers, data buffers, stack and recovery.
    pub resident: bool,
    /// Deadlines and fault exits work with the kernel tick masked.
    pub independent_clock: bool,
    /// Worst single page program, including device busy time.
    pub program_us: u32,
    /// Worst single sector erase, including device busy time.
    pub erase_us: u32,
    /// Setup, cache, comparison, restoration, margins and IRQ service lag.
    pub overhead_us: u32,
    /// Time to the next required 1 ms service, at most 1000.
    pub tick_us: u32,
    /// Remaining TIMM0 supervision slack.
    pub monitor_us: u32,
    /// Time remaining before the independent watchdog deadline.
    pub watchdog_us: u32,
    /// UART1 and UART2 respectively.
    pub uart: [Uart; 2],
    /// PC0 and PC1 respectively.
    pub edges: [Edge; 2],
}

/// First reason a proposed command cannot start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// Same-die execution cannot be excluded.
    Residency,
    /// No independent timeout path or no valid timing bound.
    Timing,
    /// UART1 or UART2 (one-based) could overflow.
    Uart(u8),
    /// PC0 or PC1 (pin number) could merge events.
    Edge(u8),
    /// The next service deadline is not met strictly.
    Tick,
    /// TIMM0 cannot supervise in time.
    Monitor,
    /// The independent deadline could expire.
    Watchdog,
}

/// One continuous blackout. Start another only after servicing peripherals,
/// accounting for elapsed time and re-establishing all entry conditions.
#[derive(Debug)]
pub struct Window {
    budget: Budget,
    spent: u32,
}

impl Window {
    /// Start accounting from the instant these headrooms were observed.
    #[must_use]
    pub const fn new(budget: Budget) -> Self {
        Self { budget, spent: 0 }
    }

    /// Worst-case time charged for every issued command, including failures.
    #[must_use]
    pub const fn spent_us(&self) -> u32 {
        self.spent
    }

    /// Cumulative blackout after the proposed command. Does not reserve time.
    /// # Errors
    /// Refuses missing evidence, overflow, exhausted headroom and deadline ties.
    pub fn assess(&self, kind: Kind) -> Result<u32, Block> {
        let b = &self.budget;
        if !b.resident {
            return Err(Block::Residency);
        }
        let cost = match kind {
            Kind::Erase => b.erase_us,
            Kind::Program => b.program_us,
        };
        if !b.independent_clock || cost == 0 || b.overhead_us == 0 {
            return Err(Block::Timing);
        }
        let total = self
            .spent
            .checked_add(cost)
            .and_then(|n| n.checked_add(b.overhead_us))
            .ok_or(Block::Timing)?;
        for (port, rx) in (1..=2).zip(b.uart) {
            if let Uart::Receiving { baud, free } = rx {
                let bytes = (u64::from(baud) * u64::from(total)).div_ceil(10_000_000);
                if baud == 0 || free > 16 || bytes > u64::from(free) {
                    return Err(Block::Uart(port));
                }
            }
        }
        for (pin, input) in (0..=1).zip(b.edges) {
            if let Edge::Live {
                spacing_us,
                pending,
            } = input
                && (pending || total >= spacing_us)
            {
                return Err(Block::Edge(pin));
            }
        }
        if total >= b.monitor_us {
            return Err(Block::Monitor);
        }
        if total >= b.watchdog_us {
            return Err(Block::Watchdog);
        }
        if b.tick_us > 1000 || total >= b.tick_us {
            return Err(Block::Tick);
        }
        Ok(total)
    }

    pub(super) fn charge(&mut self, kind: Kind) -> Result<(), Block> {
        self.spent = self.assess(kind)?;
        Ok(())
    }
}
