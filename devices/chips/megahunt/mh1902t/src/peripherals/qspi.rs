//! Read-only, single-owner QSPI identification. No MMIO, ROM calls, cache
//! maintenance or write commands. All device observations must come from an
//! independent port. The supplied port is an offline model only.
use core::{fmt, ops::Range};

#[cfg(feature = "qspi-discovery")]
pub mod discovery;
#[cfg(feature = "qspi-model")]
pub mod offline;

/// Start of the MH1902T XIP aperture. Its width does not establish capacity.
pub const BASE: u32 = 0x0100_0000;
const BOOT: u32 = 4096;
const WIP: u8 = 1;
const WEL: u8 = 2;

/// Sizes in bytes for a reviewed 24-bit NOR profile.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Geometry {
    /// Total accessible bytes. Must match the selected JEDEC density code.
    pub capacity: u32,
    /// Page size, currently 256 bytes.
    pub page: u32,
    /// Minimum erase sector, currently 4096 bytes.
    pub sector: u32,
}

/// Explicit expectations, independent of the controller response. Only for
/// parts with exponential byte density, SR1 WIP/WEL and stable SR1/SR2 reads.
/// The integrator must verify the full ID, geometry, register semantics and
/// protection policy together. Nothing here infers BP bits from a vendor ID.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Profile<'a> {
    /// Manufacturer, memory type, log2(capacity in bytes), in wire order.
    pub jedec: [u8; 3],
    /// Independently established geometry.
    pub geometry: Geometry,
    /// Exact expected idle SR1 and SR2, including protection bits.
    pub status: [u8; 2],
    /// Sorted, disjoint, nonempty absolute half-open exclusions. The first
    /// 4 KiB are always excluded even with an empty list.
    pub protected: &'a [Range<u32>],
}

impl Profile<'_> {
    fn validate(self) -> Result<(), Error> {
        let [vendor, kind, density] = self.jedec;
        let Geometry {
            capacity,
            page,
            sector,
        } = self.geometry;
        if !matches!(vendor, 0xc8 | 0xef | 0xc2 | 0x1c | 0x5e | 0x85)
            || matches!(kind, 0 | 0xff)
            || !(13..=24).contains(&density)
            || capacity != 1_u32 << density
            || page != 256
            || sector != 4096
            || self.status[0] & (WIP | WEL) != 0
            || self.status[1] == 0xff
        {
            return Err(Error::Profile);
        }
        let mut end = BASE;
        for region in self.protected {
            if region.start < end || region.is_empty() || region.end > BASE + capacity {
                return Err(Error::Protection);
            }
            end = region.end;
        }
        Ok(())
    }
}

/// A verified snapshot, not a live access lease. Mapping is a pure range
/// check against this profile. It never grants permission to modify Flash.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Identification<'a>(Profile<'a>);

impl Identification<'_> {
    /// Exact wire-order JEDEC bytes matched during identification.
    #[must_use]
    pub fn jedec(&self) -> [u8; 3] {
        self.0.jedec
    }

    /// Verified SR1 and SR2 bytes at identification.
    #[must_use]
    pub fn status(&self) -> [u8; 2] {
        self.0.status
    }

    /// Approved geometry, with capacity confirmed by matching the entire ID.
    #[must_use]
    pub fn geometry(&self) -> Geometry {
        self.0.geometry
    }

    /// Convert an absolute XIP span to its 24-bit byte offset.
    /// # Errors
    /// Reject empty, overflowing, out-of-device or excluded spans.
    pub fn offset(&self, address: u32, len: u32) -> Result<u32, Error> {
        let offset = address.checked_sub(BASE).ok_or(Error::Bounds)?;
        let end = address.checked_add(len).ok_or(Error::Bounds)?;
        if len == 0 || end > BASE + self.geometry().capacity {
            return Err(Error::Bounds);
        }
        if offset < BOOT
            || self
                .0
                .protected
                .iter()
                .any(|r| address < r.end && r.start < end)
        {
            return Err(Error::Protected);
        }
        Ok(offset)
    }

    /// Convert a device-relative byte span to its absolute XIP address.
    /// # Errors
    /// Same checks as [`Self::offset`], without truncating high bits.
    pub fn address(&self, offset: u32, len: u32) -> Result<u32, Error> {
        let address = BASE.checked_add(offset).ok_or(Error::Bounds)?;
        self.offset(address, len)?;
        Ok(address)
    }

    /// Borrow bytes from a caller-supplied immutable full-capacity model.
    /// This does not read physical memory or assert that a cache is coherent.
    /// # Errors
    /// Reject a mismatched backing image or a disallowed span.
    pub fn view<'b>(&self, image: &'b [u8], address: u32, len: u32) -> Result<&'b [u8], Error> {
        let offset = self.offset(address, len)?;
        if image.len() != self.geometry().capacity as usize {
            return Err(Error::Bounds);
        }
        image
            .get(offset as usize..(offset + len) as usize)
            .ok_or(Error::Bounds)
    }
}

/// Closed command set, single-lane 1-1-1. No raw opcode escape.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    /// Read status register 1 (8 bits).
    Status1 = 0x05,
    /// Read status register 2 (8 bits).
    Status2 = 0x35,
    /// Read JEDEC identification (24 bits).
    Jedec = 0x9f,
}

/// Only completed commands may supply data. Never use a status byte as an error code.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Reply {
    /// SR1, including WIP bit 0.
    Status1(u8),
    /// SR2 for the selected part.
    Status2(u8),
    /// Three bytes in wire order, independent of controller register packing.
    Jedec([u8; 3]),
}

/// A single observation. Cache and controller busy are distinct from NOR WIP.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Bus {
    /// Coherent and idle, no pending result.
    Idle,
    /// Cache access has not drained.
    CacheBusy,
    /// Controller command still active.
    ControllerBusy,
    /// A fresh, successful response, consumed once.
    Complete(Reply),
}

/// Port failures take precedence over any purported completed data.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Access denied or exclusive ownership lost.
    Ownership,
    /// Cache state cannot be established.
    Cache,
    /// FIFO underflow or overflow.
    Fifo,
    /// Controller rejected or lost a request.
    Controller,
}

/// Exclusive, bounded port. Each call must return without waiting. Check
/// ownership, cache coherence and FIFO errors before publishing data. A
/// backend must associate completion with the outstanding command, reject
/// stale flags and keep the resource quarantined on error or early drop.
/// Do not use an XIP controller without proving execution and IRQ safety.
pub trait ReadPort {
    /// Observe both gates and consume at most one completed result.
    /// # Errors
    /// Report uncertainty separately from the response.
    fn observe(&mut self) -> Result<Bus, Fault>;
    /// Issue once after idle. Recheck admission if the port can change.
    /// # Errors
    /// Any failure, including ambiguous admission, is terminal.
    fn issue(&mut self, command: Command) -> Result<(), Fault>;
}

/// Last reason for yielding when a shared budget expired.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Wait {
    /// Between stages or awaiting initial admission.
    Admission,
    /// Cache not idle.
    Cache,
    /// Controller not idle.
    Controller,
    /// No fresh response yet.
    Completion,
    /// SR1.WIP still set on the last status poll.
    Flash,
}

/// Admission, identification or range failure.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    /// Missing budget or ambiguous tick interval.
    Budget,
    /// Unsupported or inconsistent device expectations.
    Profile,
    /// Invalid software exclusion list.
    Protection,
    /// Malformed, overflowing or outside the capacity.
    Bounds,
    /// Intersects boot or another reserved interval.
    Protected,
    /// First failure on the exclusive port.
    Port(Fault),
    /// Lost, unexpected or mismatched completion.
    Sequence,
    /// Exact ID mismatch.
    Identity,
    /// Status differs from the approved idle pair.
    Status,
    /// Deadline or finite step budget exhausted.
    Timeout(Wait),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Phase {
    Ready,
    Identity,
    Protection,
    Confirm,
    Drain,
}

impl Phase {
    fn command(self) -> Option<Command> {
        match self {
            Self::Ready | Self::Confirm => Some(Command::Status1),
            Self::Identity => Some(Command::Jedec),
            Self::Protection => Some(Command::Status2),
            Self::Drain => None,
        }
    }
}

// One absolute deadline and one finite poll count, even across first
// contact and the subsequent strict ID check.
#[derive(Clone, Copy)]
struct Budget {
    start: u32,
    ticks: u32,
    steps: u32,
}

impl Budget {
    fn new(start: u32, ticks: u32, steps: u32) -> Result<Self, Error> {
        if ticks == 0 || ticks > i32::MAX as u32 || steps == 0 {
            return Err(Error::Budget);
        }
        Ok(Self {
            start,
            ticks,
            steps,
        })
    }

    fn take(&mut self, now: u32, wait: Wait) -> Result<(), Error> {
        if now.wrapping_sub(self.start) >= self.ticks || self.steps == 0 {
            return Err(Error::Timeout(wait));
        }
        self.steps -= 1;
        Ok(())
    }
}

/// One probe owns the port until reset. Poll from a single task. A failed
/// probe permanently latches its first error and never accesses the port
/// again. Dropping it does not establish idle or authorize reuse.
#[must_use]
pub struct Probe<'a, P> {
    port: P,
    profile: Profile<'a>,
    budget: Budget,
    phase: Phase,
    pending: bool,
    wait: Wait,
    result: Result<Option<Identification<'a>>, Error>,
}

impl<P> fmt::Debug for Probe<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Probe")
            .field("phase", &self.phase)
            .field("wait", &self.wait)
            .finish_non_exhaustive()
    }
}

impl<'a, P: ReadPort> Probe<'a, P> {
    /// Validate all inputs before touching the port. Supply a monotonic
    /// wrapping u32 tick and a separate hard step cap in case the clock stalls.
    /// Keep the same clock running through sleep and poll at intervals below
    /// 2^31 ticks, including the first poll. If continuity is uncertain, stop
    /// polling and isolate the port. Do not resume on a reset clock.
    /// # Errors
    /// Invalid profile, exclusions, zero budget or ticks greater than 2³¹−1.
    pub fn new(
        port: P,
        profile: Profile<'a>,
        now: u32,
        ticks: u32,
        steps: u32,
    ) -> Result<Self, Error> {
        let budget = Budget::new(now, ticks, steps)?;
        profile.validate()?;
        Ok(Self::validated(port, profile, budget))
    }

    fn validated(port: P, profile: Profile<'a>, budget: Budget) -> Self {
        Self {
            port,
            profile,
            budget,
            phase: Phase::Ready,
            pending: false,
            wait: Wait::Admission,
            result: Ok(None),
        }
    }

    /// At most one observation and one read request per step. Yield on
    /// `Ok(None)`. Both terminal results are stable. The absolute tick
    /// deadline is exclusive and the last allowed step may finish the probe.
    /// # Errors
    /// Latches the first timeout, port fault, protocol or device mismatch.
    pub fn step(&mut self, now: u32) -> Result<Option<Identification<'a>>, Error> {
        self.poll::<true>(now)
    }

    // Once discovery has observed idle, WIP reappearing is a status
    // change. Keep that policy out of the original probe's runtime state.
    fn poll<const ALLOW_BUSY: bool>(
        &mut self,
        now: u32,
    ) -> Result<Option<Identification<'a>>, Error> {
        if matches!(self.result, Ok(None)) {
            self.result = if let Err(error) = self.budget.take(now, self.wait) {
                Err(error)
            } else {
                match self.advance::<ALLOW_BUSY>() {
                    Ok(None) if self.budget.steps == 0 => Err(Error::Timeout(self.wait)),
                    other => other,
                }
            };
        }
        self.result
    }

    fn advance<const ALLOW_BUSY: bool>(&mut self) -> Result<Option<Identification<'a>>, Error> {
        match self.port.observe().map_err(Error::Port)? {
            Bus::CacheBusy => self.wait = Wait::Cache,
            Bus::ControllerBusy => self.wait = Wait::Controller,
            Bus::Idle if self.pending => return Err(Error::Sequence),
            Bus::Idle => {
                let Some(command) = self.phase.command() else {
                    return Ok(Some(Identification(self.profile)));
                };
                // No later observation could collect a new command.
                if self.budget.steps == 0 {
                    return Err(Error::Timeout(Wait::Admission));
                }
                self.port.issue(command).map_err(Error::Port)?;
                self.pending = true;
                if self.wait != Wait::Flash {
                    self.wait = Wait::Completion;
                }
            }
            Bus::Complete(reply) if self.pending => {
                self.pending = false;
                self.accept::<ALLOW_BUSY>(reply)?;
            }
            Bus::Complete(_) => return Err(Error::Sequence),
        }
        Ok(None)
    }

    fn accept<const ALLOW_BUSY: bool>(&mut self, reply: Reply) -> Result<(), Error> {
        self.wait = Wait::Admission;
        self.phase = match (self.phase, reply) {
            (Phase::Ready, Reply::Status1(sr)) if ALLOW_BUSY && sr & WIP != 0 => {
                self.wait = Wait::Flash;
                Phase::Ready
            }
            (Phase::Ready | Phase::Confirm, Reply::Status1(sr)) => {
                if sr != self.profile.status[0] {
                    return Err(Error::Status);
                }
                if self.phase == Phase::Ready {
                    Phase::Identity
                } else {
                    Phase::Drain
                }
            }
            (Phase::Identity, Reply::Jedec(id)) => {
                if id != self.profile.jedec {
                    return Err(Error::Identity);
                }
                Phase::Protection
            }
            (Phase::Protection, Reply::Status2(sr)) => {
                if sr != self.profile.status[1] {
                    return Err(Error::Status);
                }
                Phase::Confirm
            }
            _ => return Err(Error::Sequence),
        };
        Ok(())
    }
}

/// Offline single-command controller and NOR. No mapped memory, storage
/// mutation or controller reset. Busy responses only delay status reads.
pub struct Model {
    jedec: [u8; 3],
    status: [u8; 2],
    busy_reads: u32,
    pending: Option<Command>,
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model")
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl Model {
    /// Set independent wire values and the number of initial busy SR1 reads.
    #[must_use]
    pub fn new(jedec: [u8; 3], status: [u8; 2], busy_reads: u32) -> Self {
        Self {
            jedec,
            status,
            busy_reads,
            pending: None,
        }
    }
}

impl ReadPort for Model {
    fn observe(&mut self) -> Result<Bus, Fault> {
        Ok(Bus::Complete(match self.pending.take() {
            None => return Ok(Bus::Idle),
            Some(Command::Status1) if self.busy_reads > 0 => {
                self.busy_reads -= 1;
                Reply::Status1(self.status[0] | WIP)
            }
            Some(Command::Status1) => Reply::Status1(self.status[0]),
            Some(Command::Status2) => Reply::Status2(self.status[1]),
            Some(Command::Jedec) => Reply::Jedec(self.jedec),
        }))
    }

    fn issue(&mut self, command: Command) -> Result<(), Fault> {
        if self.pending.is_some()
            || (command != Command::Status1 && (self.busy_reads != 0 || self.status[0] & WIP != 0))
        {
            return Err(Fault::Controller);
        }
        self.pending = Some(command);
        Ok(())
    }
}
