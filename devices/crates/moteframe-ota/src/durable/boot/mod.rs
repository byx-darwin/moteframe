//! Offline secondary loader for a fixed-address Cortex-M application.
//!
//! Start with a protected [Map] and [Trust] independent of the candidate.
//! Supply the same exclusive [Storage] used for reception. A [Boot] handles
//! one [Request]. Only a verified [`Outcome::Ready`] or [`Outcome::Trial`] has
//! an entry point. The caller owns ROM validation, hardware isolation, the
//! maintenance deadline, execution handoff and the monotonic trust store.
//! No hardware controller, jump instruction or key material is provided.
//!
//! Drop the machine on reset. Never drop an unresolved medium owner to clear
//! a suspect span. [`Request::PowerOn`] rolls back abandoned work. Explicitly
//! reauthorize [`Request::Install`] with the original generation to resume a
//! still-installing image. No copy slot is an execution address.
mod control;
mod geometry;
mod image;

use super::{Backend, Error, Layout, Limits, PAGE, Release, Storage, log};
use control::{Kind, Record};
use core::{
    fmt,
    task::{Poll, ready},
};
pub use geometry::{Identity, Map, Preconditions, Trust};

/// Validated Cortex-M vectors from a complete scan of the execution window.
/// These fields describe a modeled handoff. They confer no hardware privilege.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Vector table address. Always the fixed active origin.
    pub vtor: u32,
    /// Exact initial application stack pointer.
    pub msp: u32,
    /// Thumb reset handler within the authenticated payload.
    pub reset: u32,
}

/// Opaque receipt for the current trial. Transfer it to the trusted health
/// monitor only. Never manufacture an acknowledgement from flash or a peer.
/// The monitor must discard this capability on reset.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Trial {
    binding: [u8; 32],
    generation: u32,
    prior: Identity,
    candidate: Identity,
}

impl Trial {
    /// Release whose local health must be established before confirmation.
    #[must_use]
    pub const fn candidate(self) -> Identity {
        self.candidate
    }

    /// Durable launch generation, also checked on a repeated acknowledgement.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Debug for Trial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trial")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Board-directed operation, independent of stage 3 publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Initial commissioning only. Both boot sectors must be blank and
    /// both the execution window and rollback copy must match the anchor.
    Provision,
    /// Normal reset. An unconfirmed trial or abandoned install restores the
    /// confirmed copy. A damaged active window also requires a verified copy.
    PowerOn,
    /// Fresh install or explicit resume. Supply the last stable generation
    /// returned by [`Outcome::Ready`], also on resume. Never replay after launch.
    Install(u32),
    /// The trusted local monitor has independently observed healthy execution
    /// of this particular trial. No network completion or timer is sufficient.
    Confirm(Trial),
}

/// Exactly one result. Errors never contain a runnable address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Active image matches the externally confirmed identity.
    Ready {
        /// Current trusted image.
        confirmed: Identity,
        /// Stable generation required for the next install request.
        generation: u32,
        /// Verified execution vectors.
        entry: Entry,
    },
    /// Launch has already been durably consumed. A reset now rolls back.
    Trial {
        /// Receipt for the trusted local monitor.
        trial: Trial,
        /// Verified execution vectors.
        entry: Entry,
    },
    /// Health acknowledgement committed. Atomically advance the independent
    /// trusted identity and floor, then enter `PowerOn` with that new anchor.
    /// Replay with the prior anchor and same approval is read-only.
    Advance {
        /// Next trusted identity, including its new confirmed copy.
        confirmed: Identity,
        /// Committed promotion generation.
        generation: u32,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Provision,
    Normal,
    Begin,
    Resume,
    Restore,
    Confirm,
    Advance,
}

enum Stage {
    Select,
    Proof,
    Publication,
    Verify { active: bool },
    Commit(control::Commit),
    Copy(image::CopyImage),
    Final,
    Done,
    Failed(Error),
}

/// Heap-free, one-operation machine. No interrupt, scheduler or allocator
/// required. The signed proof step performs one P-256 verification and must
/// run inside a separately budgeted maintenance window, never a 1 ms task.
pub struct Boot<'a, B> {
    storage: &'a mut Storage<B>,
    map: &'a Map<'a>,
    trust: Trust<'a>,
    binding: [u8; 32],
    request: Request,
    limits: Limits,
    started: u32,
    left: u32,
    stage: Stage,
    flow: Flow,
    control: control::Scan,
    current: Option<Record>,
    layout: Layout,
    selected: Identity,
    release: Option<Release>,
    publication: log::Scan,
    published: Option<[u8; 32]>,
    check: image::Check,
    page: [u8; PAGE as usize],
}

impl<B> fmt::Debug for Boot<'_, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Boot")
            .field("storage", &self.storage)
            .finish_non_exhaustive()
    }
}

impl<'a, B: Backend> Boot<'a, B> {
    /// Begin a new offline boot decision. Performs no medium access.
    ///
    /// # Errors
    /// Invalid geometry, inconsistent trust, invalid budgets, unproved
    /// prerequisites or an unresolved command prevent entry.
    pub fn open(
        storage: &'a mut Storage<B>,
        map: &'a Map<'a>,
        trust: Trust<'a>,
        request: Request,
        limits: Limits,
        now: u32,
    ) -> Result<Self, Error> {
        if storage.suspect().is_some() {
            return Err(Error::Uncertain);
        }
        if !(1..0x8000_0000).contains(&limits.ticks) || limits.polls == 0 {
            return Err(Error::Layout);
        }
        trust.validate()?;
        let binding = map.validate()?;
        let selected = trust.confirmed;
        Ok(Self {
            storage,
            map,
            trust,
            binding,
            request,
            limits,
            started: now,
            left: limits.polls,
            stage: Stage::Select,
            flow: Flow::Normal,
            control: control::Scan::new(),
            current: None,
            layout: map.receiver(selected.slot)?,
            selected,
            release: None,
            publication: log::Scan::new(),
            published: None,
            check: image::Check::new(),
            page: [0; PAGE as usize],
        })
    }

    /// Advance at most one medium call besides pure permission checks.
    /// Use one independent, monotonic u32 tick source from open through
    /// handoff. Observe it less than 2^31 ticks apart, including across wrap.
    /// Veto sleep with pending work. If the clock can stop or the interval
    /// cannot be guaranteed, revoke before sleeping and reconcile separately.
    /// Revocation takes priority over the inclusive tick deadline. The poll
    /// limit still terminates a stalled clock. Errors isolate any unretired
    /// operation. A healthy cold boot only reads. Never retry a failed write.
    pub fn poll(&mut self, now: u32, authorized: bool) -> Poll<Result<Outcome, Error>> {
        match self.stage {
            Stage::Failed(e) => return Poll::Ready(Err(e)),
            Stage::Done => return Poll::Ready(Err(Error::Order)),
            _ => {}
        }
        let result = if !authorized || !self.permitted() {
            Poll::Ready(Err(Error::Revoked))
        } else if self.left == 0 || now.wrapping_sub(self.started) >= self.limits.ticks {
            Poll::Ready(Err(Error::Timeout))
        } else {
            self.left -= 1;
            self.step()
        };
        match result {
            Poll::Ready(Err(e)) => {
                self.storage.isolate(e);
                self.stage = Stage::Failed(e);
            }
            Poll::Ready(Ok(_)) => self.stage = Stage::Done,
            Poll::Pending => {}
        }
        result
    }

    fn permitted(&self) -> bool {
        if matches!(self.stage, Stage::Select) || matches!(self.flow, Flow::Normal | Flow::Advance)
        {
            return true;
        }
        let b = self.storage.backend();
        (matches!(self.flow, Flow::Provision | Flow::Confirm) || b.permits(self.map.active.clone()))
            && self
                .map
                .boot_log
                .into_iter()
                .all(|a| b.permits(a..a + super::SECTOR))
    }

    fn current(&self) -> Result<Record, Error> {
        self.current.ok_or(Error::Order)
    }
    fn approved(&self) -> Result<Identity, Error> {
        self.trust.approved.ok_or(Error::Identity)
    }
    fn release(&self) -> Result<Release, Error> {
        self.release.ok_or(Error::Order)
    }

    fn select(&mut self, current: Option<Record>) -> Result<(), Error> {
        self.current = current;
        self.flow = match (self.request, current) {
            (Request::Provision, None) => Flow::Provision,
            (Request::Provision, Some(_)) => return Err(Error::Stale),
            (_, None) => return Err(Error::Dirty),
            (Request::PowerOn, Some(r))
                if r.kind == Kind::Promoted && r.confirmed == self.trust.confirmed =>
            {
                if r.pending != Some(self.approved()?) {
                    return Err(Error::Identity);
                }
                Flow::Advance
            }
            (Request::Confirm(t), Some(r))
                if r.kind == Kind::Promoted && r.confirmed == self.trust.confirmed =>
            {
                if t != self.receipt(r)? {
                    return Err(Error::Stale);
                }
                Flow::Advance
            }
            (_, Some(r)) if r.effective()? != self.trust.confirmed => return Err(Error::Identity),
            (Request::PowerOn, Some(r)) => match r.kind {
                Kind::Stable | Kind::Promoted => Flow::Normal,
                Kind::Installing | Kind::Sealed | Kind::Trial | Kind::Restoring => Flow::Restore,
            },
            (Request::Install(generation), Some(r)) => {
                let approved = self.approved()?;
                // Leave room even for the longest failure path through rollback.
                if generation.checked_add(5).is_none() {
                    return Err(Error::Conflict);
                }
                match r.kind {
                    Kind::Stable | Kind::Promoted if generation == r.generation => Flow::Begin,
                    Kind::Installing
                        if generation.checked_add(1) == Some(r.generation)
                            && r.pending == Some(approved) =>
                    {
                        Flow::Resume
                    }
                    _ => return Err(Error::Stale),
                }
            }
            (Request::Confirm(t), Some(r)) => {
                if t != self.receipt(r)? {
                    return Err(Error::Stale);
                }
                Flow::Confirm
            }
        };
        if matches!(self.flow, Flow::Advance | Flow::Confirm) {
            self.next_proof()?;
        } else {
            self.stage = Stage::Proof;
        }
        Ok(())
    }

    fn receipt(&self, r: Record) -> Result<Trial, Error> {
        let generation = match r.kind {
            Kind::Trial => r.generation,
            Kind::Promoted => r.generation - 1,
            _ => return Err(Error::Stale),
        };
        if r.pending != Some(self.approved()?) {
            return Err(Error::Identity);
        }
        Ok(Trial {
            generation,
            binding: self.binding,
            prior: r.confirmed,
            candidate: self.approved()?,
        })
    }

    fn next_proof(&mut self) -> Result<(), Error> {
        self.selected = self.approved()?;
        self.layout = self.map.receiver(self.selected.slot)?;
        self.release = None;
        self.stage = Stage::Proof;
        Ok(())
    }

    fn commit(&mut self, kind: Kind) -> Result<(), Error> {
        let pending = match kind {
            Kind::Stable | Kind::Restoring => None,
            _ => Some(self.approved()?),
        };
        self.stage = Stage::Commit(control::Commit::new(
            self.current,
            kind,
            self.trust.confirmed,
            pending,
        )?);
        Ok(())
    }

    fn verify(&mut self, active: bool) {
        self.check = image::Check::new();
        self.stage = Stage::Verify { active };
    }

    fn step(&mut self) -> Poll<Result<Outcome, Error>> {
        match &mut self.stage {
            Stage::Select => {
                let current = ready!(self.control.poll(self.storage, self.map, &self.binding))?;
                self.select(current)?;
            }
            Stage::Proof => {
                let r = ready!(image::authenticate(
                    self.storage,
                    self.map,
                    self.trust,
                    self.selected
                ))?;
                self.release = Some(r);
                if self.selected == self.trust.confirmed {
                    self.verify(self.flow == Flow::Normal);
                } else {
                    self.stage = Stage::Publication;
                }
            }
            Stage::Publication => {
                let saved = ready!(self.publication.poll(self.storage, &self.layout))?
                    .ok_or(Error::Identity)?
                    .record;
                let release = self.release()?;
                if !saved.complete
                    || saved.binding != release.binding(&self.layout)
                    || saved.offset != release.len()
                {
                    return Poll::Ready(Err(Error::Identity));
                }
                self.published = Some(saved.digest);
                self.verify(false);
            }
            Stage::Verify { active } => {
                let active = *active;
                return self.checked(active);
            }
            Stage::Copy(copy) => {
                let len = self.release.ok_or(Error::Order)?.len();
                ready!(copy.poll(self.storage, &self.layout, len, &mut self.page))?;
                self.verify(true);
            }
            Stage::Commit(commit) => {
                let r = ready!(commit.poll(
                    self.storage,
                    self.map,
                    &self.binding,
                    &mut self.control,
                    self.current
                ))?;
                self.current = Some(r);
                match r.kind {
                    Kind::Installing | Kind::Restoring => {
                        self.stage = Stage::Copy(image::CopyImage::new());
                    }
                    Kind::Sealed => self.commit(Kind::Trial)?,
                    Kind::Stable | Kind::Trial | Kind::Promoted => {
                        self.check = image::Check::new();
                        self.stage = Stage::Final;
                    }
                }
            }
            Stage::Final => {
                let r = self.release()?;
                let (entry, _) =
                    ready!(
                        self.check
                            .poll(self.storage, self.map, &self.layout, r, true)
                    )?;
                return Poll::Ready(self.outcome(entry));
            }
            Stage::Done | Stage::Failed(_) => return Poll::Ready(Err(Error::Order)),
        }
        Poll::Pending
    }

    fn checked(&mut self, active: bool) -> Poll<Result<Outcome, Error>> {
        let r = self.release()?;
        let result = ready!(
            self.check
                .poll(self.storage, self.map, &self.layout, r, active)
        );
        if matches!(result, Err(Error::Verify | Error::Vectors)) && self.flow == Flow::Normal {
            // A read failure or a lost command is never evidence of damage.
            self.flow = Flow::Restore;
            self.verify(false);
            return Poll::Pending;
        }
        let (entry, digest) = result?;
        if active {
            match self.flow {
                Flow::Normal | Flow::Advance => return Poll::Ready(self.outcome(entry)),
                Flow::Provision | Flow::Restore => self.commit(Kind::Stable)?,
                Flow::Begin if self.selected == self.trust.confirmed => self.next_proof()?,
                Flow::Begin | Flow::Resume => self.commit(Kind::Sealed)?,
                Flow::Confirm => self.commit(Kind::Promoted)?,
            }
        } else if self.selected == self.trust.confirmed {
            match self.flow {
                Flow::Provision | Flow::Begin => self.verify(true),
                Flow::Resume => self.next_proof()?,
                Flow::Restore if self.current()?.kind == Kind::Restoring => {
                    self.stage = Stage::Copy(image::CopyImage::new());
                }
                Flow::Restore => self.commit(Kind::Restoring)?,
                _ => return Poll::Ready(Err(Error::Order)),
            }
        } else {
            if self.published != Some(digest) {
                return Poll::Ready(Err(Error::Verify));
            }
            match self.flow {
                Flow::Begin => self.commit(Kind::Installing)?,
                Flow::Resume => self.stage = Stage::Copy(image::CopyImage::new()),
                Flow::Confirm | Flow::Advance => self.verify(true),
                _ => return Poll::Ready(Err(Error::Order)),
            }
        }
        Poll::Pending
    }

    fn outcome(&self, entry: Entry) -> Result<Outcome, Error> {
        let r = self.current()?;
        match r.kind {
            Kind::Trial => Ok(Outcome::Trial {
                trial: self.receipt(r)?,
                entry,
            }),
            Kind::Promoted if r.confirmed == self.trust.confirmed => Ok(Outcome::Advance {
                confirmed: self.approved()?,
                generation: r.generation,
            }),
            Kind::Stable | Kind::Promoted => Ok(Outcome::Ready {
                confirmed: self.trust.confirmed,
                generation: r.generation,
                entry,
            }),
            _ => Err(Error::Order),
        }
    }
}
