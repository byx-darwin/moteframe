//! GPIOC edge latches. One IRQ15 dispatcher owns the NVIC line and calls
//! each enabled input once per interrupt. It must handle other GPIOC sources
//! too. Serialize setup and shutdown against that dispatcher and other port
//! edits. An observed latch is not a timestamp or a hardware pulse total.
use super::{
    Error,
    Port::C,
    Register as R, Registers,
    gpio::{Pin, Pull},
    reg, update,
};
use crate::{Conflict, Pad, PinPlan};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

/// GPIOC external interrupt number (exception number 31).
pub const IRQ: u32 = 15;
const TYPE: R = reg(0x4001_d810);
const STATUS: R = reg(0x4001_d814);
const GATE: u32 = 1 << 20;

/// Each source has a separate latch on the same interrupt line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Channel {
    /// PC0, normally TRST.
    Pc0,
    /// PC1, normally TDI.
    Pc1,
}

/// GPIO trigger encoding. Disabled is reserved for teardown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Edge {
    /// Low to high.
    Rising = 1,
    /// High to low.
    Falling = 2,
    /// Either transition, without direction information.
    Both = 3,
}

/// Software lifecycle for one reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No hardware access yet.
    Reserved,
    /// Trigger enabled.
    Armed,
    /// Sampling interrupted. Mask the line and explicitly stop.
    Fault,
    /// Trigger off and debug mux restored. Create a new plan before reuse.
    Stopped,
    /// Recovery uncertain. Do not rearm or retry writes.
    RestoreFailed,
}

/// A coherent sample for one reservation. Read the pair together with [`snapshot_pair`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Acknowledged observations, modulo 2^32.
    pub events: u32,
    /// Saturating overflow count of [`Self::events`].
    pub wraps: u32,
    /// Discarded pending bit or uncertain interval. Even when false, hardware
    /// can merge multiple transitions before an acknowledgment.
    pub gap: bool,
}

/// Single-writer publication. A reader never blocks the ISR.
#[derive(Debug, Default)]
struct Totals {
    sequence: AtomicU32,
    events: AtomicU32,
    wraps: AtomicU32,
    flags: AtomicU32,
}
const GAP: u32 = 1;
const FAILED: u32 = 2;
const UNCLEARED: u32 = 4;

/// Independent capture on one debug pad. Dropping a counter does not mask
/// interrupts or release the pin. The application owns clock and NVIC policy.
#[derive(Debug)]
pub struct Counter {
    pin: Pin,
    channel: Channel,
    mode: State,
    trigger: u32,
    pull_up: bool,
    totals: Totals,
}

impl Counter {
    /// Reserve a pad without device access. Use one plan for all owners.
    /// # Errors
    /// Rejects the default debug policy, full JTAG or an existing reservation.
    pub fn claim(plan: &mut PinPlan, channel: Channel) -> Result<Self, Conflict> {
        let pad = match channel {
            Channel::Pc0 => Pad::Pc0,
            Channel::Pc1 => Pad::Pc1,
        };
        Ok(Self {
            pin: Pin::claim(plan, pad)?,
            channel,
            mode: State::Reserved,
            trigger: 0,
            pull_up: false,
            totals: Totals::default(),
        })
    }

    fn bit(&self) -> u32 {
        1 << self.channel as u8
    }
    fn field(&self, value: u32) -> u32 {
        value << (2 * self.channel as u8)
    }

    /// Inspect this reservation without MMIO.
    #[must_use]
    pub fn state(&self) -> State {
        if self.mode == State::Armed && self.totals.flags.load(SeqCst) & FAILED != 0 {
            State::Fault
        } else {
            self.mode
        }
    }

    /// One bounded read. Retry later on overlap with IRQ publication.
    #[must_use]
    pub fn snapshot(&self) -> Option<Snapshot> {
        let seq = self.totals.sequence.load(SeqCst);
        let value = Snapshot {
            events: self.totals.events.load(SeqCst),
            wraps: self.totals.wraps.load(SeqCst),
            gap: self.totals.flags.load(SeqCst) & GAP != 0,
        };
        (seq & 1 == 0 && seq == self.totals.sequence.load(SeqCst)).then_some(value)
    }

    /// Attach with IRQ15 excluded, the GPIO clock stable, a known ALT0
    /// handoff, and this source disabled. Never reset the shared GPIO block.
    /// # Errors
    /// Invalid policy or an occupied trigger fails before writes. A partial
    /// setup is rolled back once. The return value preserves the first error.
    /// Check [`Self::state`] for rollback failure and retain the reservation.
    pub fn start(&mut self, io: &mut impl Registers, edge: Edge, pull: Pull) -> Result<(), Error> {
        if self.mode != State::Reserved
            || pull == Pull::Down
            || io.read(R::Gate) & GATE == 0
            || self.active_field(io) != 0
            || io.read(R::Alt(C)) & self.field(3) != 0
        {
            return Err(Error::InvalidConfig);
        }
        self.pull_up = pull == Pull::Up;
        self.trigger = self.field(edge as u32);
        if let Err(error) = self.pin.input(io, pull) {
            if self.pin.state() == super::gpio::State::Fault {
                self.restore(io, true);
            }
            return Err(error);
        }
        if !self.drain(io) {
            self.restore(io, false);
            return Err(Error::Readback);
        }
        if let Err(error) = update(io, TYPE, self.field(3), self.trigger) {
            self.disarm(io);
            return Err(error);
        }
        if !self.owns_input(io) {
            self.disarm(io);
            return Err(Error::Readback);
        }
        self.mode = State::Armed;
        Ok(())
    }

    fn active_field(&self, io: &mut impl Registers) -> u32 {
        io.read(TYPE) & self.field(3)
    }

    fn owns_input(&self, io: &mut impl Registers) -> bool {
        io.read(R::Gate) & GATE != 0
            && self.active_field(io) == self.trigger
            && self.input_matches(io)
    }

    fn input_matches(&self, io: &mut impl Registers) -> bool {
        io.read(R::Alt(C)) & self.field(3) == self.field(1)
            && io.read(R::Direction(C)) & self.bit() != 0
            && (io.read(R::Pull(C)) & self.bit() != 0) == self.pull_up
    }

    /// Service once from the single, non-reentrant IRQ15 dispatcher. Never
    /// call from another writer. Tasks may read snapshots concurrently.
    /// Call for each owned source even if the
    /// previous one had no pending bit. Inactive reservations do no MMIO.
    /// # Errors
    /// On error the dispatcher must mask IRQ15 and arrange explicit shutdown.
    /// Never loop on a reasserted bit or clear the whole port. A stuck bit
    /// cannot be distinguished from a new edge during acknowledgment.
    pub fn on_irq(&self, io: &mut impl Registers) -> Result<bool, Error> {
        match self.state() {
            State::Reserved | State::Stopped => return Ok(false),
            State::Fault | State::RestoreFailed => return Err(Error::RecoveryRequired),
            State::Armed => {}
        }
        let seq = self.totals.sequence.load(SeqCst);
        if seq & 1 != 0 {
            return Err(Error::RecoveryRequired);
        }
        // IRQ15 cannot preempt itself. Publish using word loads and stores
        // only: a strong compare-exchange can spin on Cortex-M3 preemption.
        self.totals.sequence.store(seq.wrapping_add(1), SeqCst);
        let result = self.service(io);
        self.totals.sequence.store(seq.wrapping_add(2), SeqCst);
        result
    }

    fn service(&self, io: &mut impl Registers) -> Result<bool, Error> {
        if !self.owns_input(io) {
            self.totals.flags.store(GAP | FAILED, SeqCst);
            return Err(Error::Readback);
        }
        let pending = io.read(STATUS);
        if pending & self.bit() == 0 {
            return Ok(false);
        }
        if !self.ack(io, pending) {
            self.totals.flags.store(GAP | FAILED | UNCLEARED, SeqCst);
            return Err(Error::Readback);
        }
        self.totals.increment();
        Ok(true)
    }

    // Direct W1C only. Check that previously pending neighbors survived.
    // The sole dispatcher must treat a mismatch as a gap for the group.
    fn ack(&self, io: &mut impl Registers, pending: u32) -> bool {
        let neighbors = pending & 0xffff & !self.bit();
        io.write(STATUS, self.bit());
        let after = io.read(STATUS);
        after & self.bit() == 0 && after & neighbors == neighbors && io.read(R::Gate) & GATE != 0
    }

    // Outside the counting interval. Report any discarded latch. Never
    // issue a second ACK for an uncertain first write.
    fn drain(&mut self, io: &mut impl Registers) -> bool {
        let pending = io.read(STATUS);
        if pending & self.bit() == 0 {
            return true;
        }
        let flags = self.totals.flags.get_mut();
        *flags |= GAP;
        *flags & UNCLEARED == 0 && self.ack(io, pending)
    }

    /// Mask only the owned source and restore the saved debug pin. The
    /// dispatcher must exclude IRQ15 throughout this call. Other channels
    /// and the shared clock are left alone.
    /// # Errors
    /// An unused reservation is invalid. A failed shutdown is terminal.
    pub fn stop(&mut self, io: &mut impl Registers) -> Result<(), Error> {
        match self.mode {
            State::Reserved => Err(Error::InvalidConfig),
            State::Stopped => Ok(()),
            State::RestoreFailed => Err(Error::RecoveryRequired),
            State::Armed | State::Fault => {
                self.disarm(io);
                if self.mode == State::Stopped {
                    Ok(())
                } else {
                    Err(Error::RecoveryRequired)
                }
            }
        }
    }

    fn disarm(&mut self, io: &mut impl Registers) {
        if io.read(R::Gate) & GATE == 0 {
            return self.recovery_failed();
        }
        let field = self.active_field(io);
        if field != 0 && (field != self.trigger || update(io, TYPE, self.field(3), 0).is_err()) {
            return self.recovery_failed();
        }
        // A failed arm write may leave the field at zero. Once armed,
        // unexpected disarm means the counting interval is uncertain.
        if (field == 0 && self.mode == State::Armed) || !self.input_matches(io) {
            return self.recovery_failed();
        }
        let drained = self.drain(io);
        self.restore(io, drained);
    }

    fn restore(&mut self, io: &mut impl Registers, drained: bool) {
        if self.pin.stop(io).is_err() || !drained || io.read(R::Gate) & GATE == 0 {
            return self.recovery_failed();
        }
        self.mode = State::Stopped;
    }

    fn recovery_failed(&mut self) {
        *self.totals.flags.get_mut() |= GAP;
        self.mode = State::RestoreFailed;
    }
}

impl Totals {
    fn increment(&self) {
        // Only the IRQ writer holding the odd sequence may change totals.
        let events = self.events.load(SeqCst).wrapping_add(1);
        self.events.store(events, SeqCst);
        if events == 0 {
            let wraps = self.wraps.load(SeqCst);
            self.wraps.store(wraps.saturating_add(1), SeqCst);
            if wraps == u32::MAX {
                self.flags.store(GAP, SeqCst);
            }
        }
    }
}

/// Read two counters at a common instant without masking interrupts. Returns
/// `None` on overlap. As with [`Counter::snapshot`], fewer than 2^31 ISR
/// publications must occur during one read attempt.
#[must_use]
pub fn snapshot_pair(a: &Counter, b: &Counter) -> Option<(Snapshot, Snapshot)> {
    let seq = a.totals.sequence.load(SeqCst);
    let pair = (a.snapshot()?, b.snapshot()?);
    (seq == a.totals.sequence.load(SeqCst)).then_some(pair)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_wraps_saturate_and_flag_loss() {
        let totals = Totals::default();
        totals.events.store(u32::MAX, SeqCst);
        totals.wraps.store(u32::MAX - 1, SeqCst);
        totals.increment();
        assert_eq!(totals.events.load(SeqCst), 0);
        assert_eq!(totals.wraps.load(SeqCst), u32::MAX);
        assert_eq!(totals.flags.load(SeqCst), 0);
        totals.events.store(u32::MAX, SeqCst);
        totals.increment();
        assert_eq!(totals.events.load(SeqCst), 0);
        assert_eq!(totals.wraps.load(SeqCst), u32::MAX);
        assert_eq!(totals.flags.load(SeqCst), GAP);
    }

    #[test]
    fn interrupted_publication_has_no_torn_snapshot() -> Result<(), Conflict> {
        let mut plan = PinPlan::with_debug_pad_reuse();
        let a = Counter::claim(&mut plan, Channel::Pc0)?;
        let b = Counter::claim(&mut plan, Channel::Pc1)?;
        a.totals.sequence.store(u32::MAX, SeqCst);
        a.totals.events.store(u32::MAX, SeqCst);
        assert!(a.snapshot().is_none());
        assert!(snapshot_pair(&a, &b).is_none());
        assert!(snapshot_pair(&b, &a).is_none());
        assert_eq!(b.snapshot(), Some(Snapshot::default()));
        a.totals.increment();
        a.totals.sequence.store(0, SeqCst);
        assert_eq!(
            snapshot_pair(&a, &b),
            Some((
                Snapshot {
                    events: 0,
                    wraps: 1,
                    gap: false
                },
                Snapshot::default()
            ))
        );
        Ok(())
    }
}
