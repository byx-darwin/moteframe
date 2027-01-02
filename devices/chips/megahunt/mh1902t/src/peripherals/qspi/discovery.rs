//! Offline first contact. The baseline is independently reviewed before any
//! observation. Neither a family match nor an observed ID approves a command.
//! A second, strict [`Probe`] checks the same ID and both idle status bytes.
//! No production profiles, MMIO, loader, reset or writable access are supplied.

use super::{
    Budget, Bus, Command, Error, Geometry, Probe, Profile, ReadPort, Reply, WEL, WIP, Wait,
};
use core::fmt;

pub mod registers;

/// Explicit prerequisite for the two common commands, independent of the ID.
/// Only a simulation contract in this release. Never try modes until one works.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Baseline {
    /// No admission, including reads of cache/controller state.
    Unverified,
    /// Single-lane SPI, 05 is SR1 (WIP/WEL), 9F is the three-byte JEDEC ID.
    Reviewed111,
}

/// One independently reviewed full ID. Unknown parts need no placeholder.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Device<'a> {
    /// Known ID for which the status command contract is absent or incompatible.
    IdentityOnly([u8; 3]),
    /// Explicitly approved 35 as an eight-bit SR2 read for this exact part.
    /// Never use an observed status as the expected protection policy.
    Reviewed35(Profile<'a>),
}

impl fmt::Debug for Device<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IdentityOnly(_) => "IdentityOnly(..)",
            Self::Reviewed35(_) => "Reviewed35(..)",
        })
    }
}

impl Device<'_> {
    fn id(self) -> [u8; 3] {
        match self {
            Self::IdentityOnly(id) => id,
            Self::Reviewed35(profile) => profile.jedec,
        }
    }
}

/// Terminal reason. No error admits a subsequent command or retry.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The initial bus mode and common reads have not been established.
    Baseline,
    /// Duplicate or malformed catalog entry, including an ambiguous policy.
    Catalog,
    /// Floating, shorted or otherwise invalid manufacturer byte.
    InvalidId,
    /// No exact match. This includes same-family, different type/density IDs.
    UnknownId,
    /// No approval for SR2, or a mode-changing command conflict.
    UnsupportedStatus,
    /// Same error vocabulary as [`Probe`] for device, deadline and bus faults.
    Check(Error),
}

/// Verified diagnostic result only. Cannot act as a Flash range or write lease.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct Snapshot {
    id: [u8; 3],
    status: [u8; 2],
    geometry: Geometry,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot").finish_non_exhaustive()
    }
}

impl Snapshot {
    /// The complete ID matched in two independent transactions.
    #[must_use]
    pub fn jedec(self) -> [u8; 3] {
        self.id
    }
    /// Verified idle SR1/SR2 pair.
    #[must_use]
    pub fn status(self) -> [u8; 2] {
        self.status
    }
    /// Catalog geometry consistent with this ID. No capacity measurement.
    #[must_use]
    pub fn geometry(self) -> Geometry {
        self.geometry
    }
}

/// A first contact owns the port through the final drain. Poll in one task.
/// Dropping a pending/failed discovery never implies hardware idle.
#[must_use]
pub struct Discovery<'a, P> {
    port: Option<P>,
    catalog: &'a [Device<'a>],
    verify: Option<Probe<'a, P>>,
    budget: Budget,
    wait: Wait,
    pending: bool,
    idle: Option<u8>,
    observed: Option<[u8; 3]>,
    result: Result<Option<Snapshot>, Failure>,
}

impl<P> fmt::Debug for Discovery<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Discovery")
            .field("checking", &self.verify.is_some())
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl<'a, P: ReadPort> Discovery<'a, P> {
    /// Validate the entire catalog before I/O. Empty catalogs permit observing
    /// an untrusted ID only. IDs must be unique and in ascending wire order.
    /// Use one wrapping monotonic u32 clock. The exclusive deadline is
    /// 1..=2^31-1 ticks from `now`. Keep each gap from construction or
    /// the previous step below 2^31 ticks. Do not sleep unless the clock
    /// advances through sleep and the same bound holds. If continuity or
    /// the gap is uncertain, stop polling and keep the port isolated.
    /// Both phases share one nonzero step cap even on a stalled clock.
    /// # Errors
    /// Reject uncertain mode, invalid budget, ambiguous IDs, incompatible
    /// commands, invalid geometry, status expectations or protection spans.
    pub fn new(
        port: P,
        baseline: Baseline,
        catalog: &'a [Device<'a>],
        now: u32,
        ticks: u32,
        steps: u32,
    ) -> Result<Self, Failure> {
        if baseline != Baseline::Reviewed111 {
            return Err(Failure::Baseline);
        }
        let budget = Budget::new(now, ticks, steps).map_err(Failure::Check)?;
        let mut previous = None;
        for entry in catalog {
            let id = entry.id();
            if matches!(id[0], 0 | 255) || previous.is_some_and(|last| last >= id) {
                return Err(Failure::Catalog);
            }
            previous = Some(id);
            if let Device::Reviewed35(profile) = entry {
                // Some C2 parts enter QPI on 35. Exclude the family from
                // this policy, even if accidentally marked reviewed.
                if id[0] == 0xc2 {
                    return Err(Failure::UnsupportedStatus);
                }
                profile.validate().map_err(Failure::Check)?;
            }
        }
        Ok(Self {
            port: Some(port),
            catalog,
            verify: None,
            budget,
            wait: Wait::Admission,
            pending: false,
            idle: None,
            observed: None,
            result: Ok(None),
        })
    }

    /// Raw first observation, even on subsequent refusal. Untrusted evidence
    /// only. Never derive a catalog, permission or capacity from this value.
    #[must_use]
    pub fn observed_jedec(&self) -> Option<[u8; 3]> {
        self.observed
    }

    /// At most one observation and one issue per call. Both phases use the
    /// original exclusive deadline and share the remaining observation cap.
    /// # Errors
    /// Latches the first failure. Later calls perform no further I/O.
    pub fn step(&mut self, now: u32) -> Result<Option<Snapshot>, Failure> {
        if matches!(self.result, Ok(None)) {
            self.result = if let Some(probe) = &mut self.verify {
                probe
                    .poll::<false>(now)
                    .map(|id| {
                        id.map(|id| Snapshot {
                            id: id.jedec(),
                            status: id.status(),
                            geometry: id.geometry(),
                        })
                    })
                    .map_err(Failure::Check)
            } else if let Err(error) = self.budget.take(now, self.wait) {
                Err(Failure::Check(error))
            } else {
                match self.first() {
                    Ok(()) if self.budget.steps == 0 => {
                        Err(Failure::Check(Error::Timeout(self.wait)))
                    }
                    Ok(()) => Ok(None),
                    Err(error) => Err(error),
                }
            };
        }
        self.result
    }

    fn first(&mut self) -> Result<(), Failure> {
        let port = self.port.as_mut().ok_or(Failure::Check(Error::Sequence))?;
        let fault = |e| Failure::Check(Error::Port(e));
        match port.observe().map_err(fault)? {
            Bus::CacheBusy => self.wait = Wait::Cache,
            Bus::ControllerBusy => self.wait = Wait::Controller,
            Bus::Idle if !self.pending => {
                if self.budget.steps == 0 {
                    return Err(Failure::Check(Error::Timeout(Wait::Admission)));
                }
                let command = if self.idle.is_none() {
                    Command::Status1
                } else {
                    Command::Jedec
                };
                port.issue(command).map_err(fault)?;
                self.pending = true;
                if self.wait != Wait::Flash {
                    self.wait = Wait::Completion;
                }
            }
            Bus::Complete(Reply::Status1(sr)) if self.pending && self.idle.is_none() => {
                self.pending = false;
                if sr & WEL != 0 {
                    return Err(Failure::Check(Error::Status));
                }
                if sr & WIP == 0 {
                    self.idle = Some(sr);
                    self.wait = Wait::Admission;
                } else {
                    self.wait = Wait::Flash;
                }
            }
            Bus::Complete(Reply::Jedec(id)) if self.pending && self.idle.is_some() => {
                self.pending = false;
                self.observed = Some(id);
                self.verify_part(id)?;
            }
            _ => return Err(Failure::Check(Error::Sequence)),
        }
        Ok(())
    }

    fn verify_part(&mut self, id: [u8; 3]) -> Result<(), Failure> {
        if matches!(id[0], 0 | 255) {
            return Err(Failure::InvalidId);
        }
        let index = self
            .catalog
            .binary_search_by_key(&id, |d| d.id())
            .map_err(|_| Failure::UnknownId)?;
        let Device::Reviewed35(profile) = self.catalog[index] else {
            return Err(Failure::UnsupportedStatus);
        };
        if self.idle != Some(profile.status[0]) {
            return Err(Failure::Check(Error::Status));
        }
        if self.budget.steps == 0 {
            return Err(Failure::Check(Error::Timeout(Wait::Admission)));
        }
        // Transfer the sole owner. Probe repeats SR1 and the complete ID
        // before 35 and waits for a clean final drain.
        let port = self.port.take().ok_or(Failure::Check(Error::Sequence))?;
        self.verify = Some(Probe::validated(port, profile, self.budget));
        Ok(())
    }
}
