//! Scripted register snapshots for single-owner, offline diagnostics.
//!
//! These are synthetic fields, not vendor offsets or an MMIO layout. A tag
//! models the freshness proof required from any future backend. An MCU need
//! not expose such a field. No commands leave the simulator.
use super::{Bus, Command, ReadPort, Reply};
use crate::peripherals::qspi::Fault;
use core::fmt;

const OWNED: u32 = 1;
const CACHE_BUSY: u32 = 2;
const ACTIVE: u32 = 4;
const DONE: u32 = 8;
const FIFO_ERROR: u32 = 16;
const CACHE_ERROR: u32 = 32;

/// One controller observation. All non-result fields must be zero except
/// flags and the optional admission recheck on idle.
#[derive(Clone, Copy)]
pub struct Sample {
    /// Low bits in order: owned, cache busy, controller busy, done, FIFO
    /// failure, cache failure. Higher bits signal controller failure.
    pub flags: u32,
    /// A second flags sample taken immediately before issue. Requires 1.
    pub recheck: u32,
    /// One-based sequence of the command that completed.
    pub tag: u32,
    /// Echoed response width in bits shifted by eight, plus the read opcode.
    pub frame: u32,
    /// Synthetic little-endian packing. Wire byte zero is the low byte.
    pub data: u32,
}

impl fmt::Debug for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sample").finish_non_exhaustive()
    }
}

/// One trace, one lifetime claim. Counters are available after the owner is
/// dropped, including on timeout and cancellation. No backing Flash bytes.
pub struct Bank<'a> {
    trace: &'a [Sample],
    claimed: bool,
    observed: usize,
    issued: u32,
}

impl fmt::Debug for Bank<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bank")
            .field("claimed", &self.claimed)
            .field("observed", &self.observed)
            .field("issued", &self.issued)
            .finish_non_exhaustive()
    }
}

impl<'a> Bank<'a> {
    /// Construct a new, isolated simulation. Missing observations fail closed.
    #[must_use]
    pub fn new(trace: &'a [Sample]) -> Self {
        Self {
            trace,
            claimed: false,
            observed: 0,
            issued: 0,
        }
    }

    /// Acquire one exclusive simulation port. The bank cannot be
    /// reopened, even when an owner exits before the first command.
    /// # Errors
    /// Reject a repeated claim.
    pub fn claim(&mut self) -> Result<impl ReadPort + fmt::Debug + '_, Fault> {
        if self.claimed {
            return Err(Fault::Ownership);
        }
        self.claimed = true;
        Ok(Port {
            bank: self,
            pending: None,
            admission: None,
            fault: None,
        })
    }

    /// Number of register snapshots consumed.
    #[must_use]
    pub fn observed(&self) -> usize {
        self.observed
    }

    /// Number of read commands admitted to the simulated controller.
    #[must_use]
    pub fn issued(&self) -> u32 {
        self.issued
    }
}

struct Port<'p, 'a> {
    bank: &'p mut Bank<'a>,
    pending: Option<Command>,
    admission: Option<u32>,
    fault: Option<Fault>,
}

impl fmt::Debug for Port<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Port").finish_non_exhaustive()
    }
}

fn check(flags: u32) -> Result<(), Fault> {
    if flags & OWNED == 0 {
        return Err(Fault::Ownership);
    }
    if flags & FIFO_ERROR != 0 {
        return Err(Fault::Fifo);
    }
    if flags & CACHE_ERROR != 0 {
        return Err(Fault::Cache);
    }
    if flags & !(OWNED | CACHE_BUSY | ACTIVE | DONE) != 0 {
        return Err(Fault::Controller);
    }
    Ok(())
}

impl Port<'_, '_> {
    fn sample(&mut self) -> Result<Bus, Fault> {
        self.admission = None;
        let s = self
            .bank
            .trace
            .get(self.bank.observed)
            .ok_or(Fault::Controller)?;
        self.bank.observed += 1;
        check(s.flags)?;
        if s.flags & DONE != 0 {
            let command = self.pending.take().ok_or(Fault::Controller)?;
            let bits = if command == Command::Jedec { 24 } else { 8 };
            if s.flags != OWNED | DONE
                || s.recheck != 0
                || s.tag != self.bank.issued
                || s.frame != ((bits << 8) | command as u32)
                || s.data >> bits != 0
            {
                return Err(Fault::Controller);
            }
            let [first, second, third, _] = s.data.to_le_bytes();
            return Ok(Bus::Complete(match command {
                Command::Jedec => Reply::Jedec([first, second, third]),
                Command::Status1 => Reply::Status1(first),
                Command::Status2 => Reply::Status2(first),
            }));
        }
        if s.frame != 0 || s.tag != 0 || s.data != 0 || (s.flags != OWNED && s.recheck != 0) {
            return Err(Fault::Controller);
        }
        if s.flags & CACHE_BUSY != 0 {
            return Ok(Bus::CacheBusy);
        }
        if s.flags & ACTIVE != 0 {
            return Ok(Bus::ControllerBusy);
        }
        if self.pending.is_some() {
            return Err(Fault::Controller);
        }
        self.admission = Some(s.recheck);
        Ok(Bus::Idle)
    }

    fn launch(&mut self, command: Command) -> Result<(), Fault> {
        let flags = self.admission.take().ok_or(Fault::Controller)?;
        check(flags)?;
        if flags & CACHE_BUSY != 0 {
            return Err(Fault::Cache);
        }
        if flags != OWNED || self.pending.is_some() {
            return Err(Fault::Controller);
        }
        self.bank.issued = self.bank.issued.checked_add(1).ok_or(Fault::Controller)?;
        self.pending = Some(command);
        Ok(())
    }
}

impl ReadPort for Port<'_, '_> {
    fn observe(&mut self) -> Result<Bus, Fault> {
        if let Some(e) = self.fault {
            return Err(e);
        }
        self.sample().inspect_err(|e| self.fault = Some(*e))
    }
    fn issue(&mut self, command: Command) -> Result<(), Fault> {
        if let Some(e) = self.fault {
            return Err(e);
        }
        self.launch(command).inspect_err(|e| self.fault = Some(*e))
    }
}
