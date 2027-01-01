//! Opt-in, allocation-free OTA staging on 256 B pages and 4 KiB sectors.
//!
//! Keep a single [Storage] outside the transport. [`Receiver::open`] starts a
//! read-only reconstruction with a newly approved [Release]. Poll until
//! [`Event::Empty`], [`Event::ResumeAt`] or [`Event::Verified`]. Then [`Receiver::start`]
//! accepts one command at a time. A DATA acknowledgement advances the live
//! stream, only [`Progress::durable`] survives a receiver reset. Publication
//! marks a verified **candidate** only. No boot slot or active image is written.
//!
//! Board policy owns authentication, maintenance windows, session fencing,
//! journal retirement and recovery of a suspect port. Stop accepting packets
//! on disconnect. Dropping the receiver during an outstanding mutation leaves
//! its owner isolated even if every byte appears correct.

#[cfg(feature = "boot")]
pub mod boot;
mod layout;
mod log;
mod storage;

use crate::crc_update;
use core::{
    fmt,
    task::{Poll, ready},
};
pub use layout::{Layout, Release};
use log::{Append, Entry, Record, Scan};
use sha2::{Digest, Sha256};
pub use storage::{Backend, Fault, Mutation, Operation, Storage, Suspect};

/// Program page and maximum DATA payload, in bytes.
pub const PAGE: u32 = 256;
/// Erase unit and checkpoint interval, in bytes.
pub const SECTOR: u32 = 4096;

/// Per-command limits, also applied to initial journal and prefix recovery.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Deadline in monotonic ticks, in 1..2^31. Expiration is inclusive.
    pub ticks: u32,
    /// Maximum steps, including busy polls, even if the clock stops.
    pub polls: u32,
}

/// Byte counts relative to the start of the raw image.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Bytes consumed into the page buffer, possibly not programmed.
    pub received: u32,
    /// Contiguous data independently read back after programming.
    pub verified: u32,
    /// Last committed, verified boundary. Exact image length after FINISH.
    pub durable: u32,
}

/// One request. The receiver copies DATA before returning from start.
#[derive(Clone, Copy)]
pub enum Command<'a> {
    /// Start at zero, only on a blank journal.
    Begin,
    /// Echo exactly the locally recovered sector boundary.
    Resume(u32),
    /// Image-relative offset and 1..=256 contiguous bytes.
    Data(u32, &'a [u8]),
    /// Verify the entire candidate. A repeated FINISH is read-only.
    Finish,
}

impl fmt::Debug for Command<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Begin => f.write_str("Begin"),
            Self::Resume(o) => f.debug_tuple("Resume").field(o).finish(),
            Self::Data(o, b) => f.debug_tuple("Data").field(o).field(&b.len()).finish(),
            Self::Finish => f.write_str("Finish"),
        }
    }
}

/// The single successful response of an open or command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Both journal sectors completely erased. BEGIN is allowed.
    Empty,
    /// Reauthorized identity and reread prefix agree. Await RESUME.
    /// This proves local continuity only. A consistently wrong stream still
    /// fails final verification. Retiring such a session is board policy.
    ResumeAt(u32),
    /// BEGIN or RESUME accepted.
    Receiving,
    /// DATA accepted. Inspect [Progress] for live, read-back and durable offsets.
    Accepted,
    /// Complete committed candidate verified against the approved image.
    Verified,
}

/// Rejection reason. A failed receiver cannot be reused. Inspect the storage
/// owner separately before rebuilding, even on cancellation or timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Bad geometry, overlap, bounds or timing configuration.
    Layout,
    /// Release, target binding or rollback floor mismatch.
    Identity,
    /// Invalid initial stack pointer or linked handler.
    Vectors,
    /// An earlier step is still pending. This rejection preserves it.
    Busy,
    /// Unexpected command, offset, length or completion order.
    Order,
    /// A nonblank journal without a usable record, or malformed committed data.
    Dirty,
    /// Journal generations or content conflict.
    Conflict,
    /// Ticket or committed predecessor changed unexpectedly.
    Stale,
    /// Read error or definite pre-issue refusal.
    Media,
    /// Readback, image, padding or prefix mismatch.
    Verify,
    /// Poll or tick limit reached.
    Timeout,
    /// Maintenance authorization or range permission withdrawn.
    Revoked,
    /// Suspect medium. No automatic retries or new sessions.
    Uncertain,
}

#[derive(Clone, Copy)]
enum Idle {
    Empty,
    Suspended,
    Receiving,
    Published,
}

enum State {
    Load,
    Idle(Idle),
    Start,
    Buffer,
    Erase,
    Program,
    Check { publish: bool, pos: u32 },
    Save(Append),
    Failed(Error),
}

/// Exclusive receiver. All long scans, erases, readbacks and journal
/// transitions are split into externally scheduled steps. No heap or ISR.
pub struct Receiver<'a, B> {
    storage: &'a mut Storage<B>,
    layout: &'a Layout,
    release: Release,
    binding: [u8; 32],
    limits: Limits,
    started: u32,
    left: u32,
    state: State,
    scan: Scan,
    current: Option<Entry>,
    progress: Progress,
    hash: Sha256,
    crc: u32,
    page: [u8; PAGE as usize],
    frame: [u8; PAGE as usize],
    buffered: usize,
}

impl<B> fmt::Debug for Receiver<'_, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receiver")
            .field("progress", &self.progress)
            .field("storage", &self.storage)
            .finish_non_exhaustive()
    }
}

impl<'a, B: Backend> Receiver<'a, B> {
    /// Admit a board-approved image newer than the confirmed sequence.
    /// The supplied owner must be idle. Reopening never implicitly resumes.
    ///
    /// # Errors
    /// Reject incompatible images, denied ranges, invalid limits and owners
    /// with an outstanding or uncertain command before touching flash.
    pub fn open(
        storage: &'a mut Storage<B>,
        layout: &'a Layout,
        release: Release,
        confirmed_sequence: u32,
        limits: Limits,
        now: u32,
    ) -> Result<Self, Error> {
        if storage.suspect().is_some() {
            return Err(Error::Uncertain);
        }
        if !(1..0x8000_0000).contains(&limits.ticks) || limits.polls == 0 {
            return Err(Error::Layout);
        }
        layout.validate(release, confirmed_sequence)?;
        if !layout.permitted(storage.backend()) {
            return Err(Error::Revoked);
        }
        Ok(Self {
            storage,
            layout,
            release,
            binding: release.binding(layout),
            limits,
            started: now,
            left: limits.polls,
            state: State::Load,
            scan: Scan::new(),
            current: None,
            progress: Progress::default(),
            hash: Sha256::new(),
            crc: u32::MAX,
            page: [0xff; PAGE as usize],
            frame: [0; PAGE as usize],
            buffered: 0,
        })
    }

    /// Read-only diagnostics. Do not use interior mutability to bypass the owner.
    #[must_use]
    pub fn backend(&self) -> &B {
        self.storage.backend()
    }

    /// Snapshot only. After failure re-open and wait for fresh local evidence.
    #[must_use]
    pub const fn progress(&self) -> Progress {
        self.progress
    }

    /// Queue one command without accessing the medium. Use only on an
    /// authenticated session. Drive [`Self::poll`] until the terminal response.
    ///
    /// # Errors
    /// [`Error::Busy`] leaves the previous command pending. Malformed and
    /// out-of-order traffic terminates this session without extra writes.
    pub fn start(&mut self, command: Command<'_>, now: u32) -> Result<(), Error> {
        let idle = match self.state {
            State::Idle(i) => i,
            State::Failed(e) => return Err(e),
            _ => return Err(Error::Busy),
        };
        self.started = now;
        self.left = self.limits.polls;
        self.state = match (idle, command) {
            (Idle::Empty, Command::Begin) => State::Start,
            (Idle::Suspended, Command::Resume(offset)) if offset == self.progress.durable => {
                State::Start
            }
            (Idle::Receiving, Command::Data(offset, bytes))
                if offset == self.progress.received
                    && !bytes.is_empty()
                    && bytes.len() <= PAGE as usize
                    && bytes.len() <= (self.release.len() - offset) as usize =>
            {
                self.frame[..bytes.len()].copy_from_slice(bytes);
                self.buffered = bytes.len();
                State::Buffer
            }
            (Idle::Receiving, Command::Finish) if self.progress.verified == self.release.len() => {
                self.begin_check(true)
            }
            (Idle::Published, Command::Finish) => State::Load,
            _ => {
                self.state = State::Failed(Error::Order);
                return Err(Error::Order);
            }
        };
        Ok(())
    }

    /// Advance one bounded step (at most one backend call besides pure
    /// permission checks). Use an independent wrapping clock with reads less
    /// than a half-period apart. After Ready wait for a new command.
    /// Pass false on revocation, including while waiting for completion.
    pub fn poll(&mut self, now: u32, authorized: bool) -> Poll<Result<Event, Error>> {
        if let State::Failed(e) = self.state {
            return Poll::Ready(Err(e));
        }
        let result = if !authorized || !self.layout.permitted(self.backend()) {
            Poll::Ready(Err(Error::Revoked))
        } else if matches!(self.state, State::Idle(_)) {
            Poll::Ready(Err(Error::Order))
        } else if self.left == 0 || now.wrapping_sub(self.started) >= self.limits.ticks {
            Poll::Ready(Err(Error::Timeout))
        } else {
            self.left -= 1;
            self.step()
        };
        if let Poll::Ready(Err(e)) = result {
            self.storage.isolate(e);
            self.state = State::Failed(e);
        }
        result
    }

    fn respond(&mut self, mode: Idle, event: Event) -> Poll<Result<Event, Error>> {
        self.state = State::Idle(mode);
        Poll::Ready(Ok(event))
    }

    fn begin_check(&mut self, publish: bool) -> State {
        self.hash = Sha256::new();
        self.crc = u32::MAX;
        State::Check { publish, pos: 0 }
    }

    fn digest(&self) -> [u8; 32] {
        self.hash.clone().finalize().into()
    }

    fn checkpoint(&self, complete: bool) -> State {
        let record = Record {
            binding: self.binding,
            offset: self.progress.verified,
            digest: self.digest(),
            complete,
        };
        State::Save(Append::new(self.current, record))
    }

    fn step(&mut self) -> Poll<Result<Event, Error>> {
        match &mut self.state {
            State::Start => return self.respond(Idle::Receiving, Event::Receiving),
            State::Load => {
                let entry = ready!(self.scan.poll(self.storage, self.layout))?;
                if self.current.is_some() && self.current != entry {
                    return Poll::Ready(Err(Error::Stale));
                }
                let Some(found) = entry else {
                    return self.respond(Idle::Empty, Event::Empty);
                };
                let r = found.record;
                if r.binding != self.binding {
                    return Poll::Ready(Err(Error::Identity));
                }
                if (r.complete && r.offset != self.release.len())
                    || (!r.complete
                        && (!r.offset.is_multiple_of(SECTOR) || r.offset >= self.release.len()))
                {
                    return Poll::Ready(Err(Error::Dirty));
                }
                self.current = entry;
                self.state = self.begin_check(false);
            }
            State::Save(append) => {
                let entry =
                    ready!(append.poll(self.storage, self.layout, &mut self.scan, self.current))?;
                self.current = Some(entry);
                self.progress.durable = entry.record.offset;
                if entry.record.complete {
                    return self.respond(Idle::Published, Event::Verified);
                }
                self.state = if entry.record.offset == 0 {
                    State::Erase
                } else {
                    State::Buffer
                };
            }
            State::Check { publish, pos } => {
                let (publish, pos) = (*publish, *pos);
                return self.check(publish, pos);
            }
            State::Buffer => return self.buffer(),
            State::Erase => {
                let address = self.layout.candidate.start + self.progress.verified;
                ready!(self.storage.write(address, Mutation::Erase))?;
                self.state = State::Program;
            }
            State::Program => {
                let address = self.layout.candidate.start + self.progress.verified;
                ready!(self.storage.write(address, Mutation::Program(&self.page)))?;
                // The owner compared every byte of this page including tail padding.
                let used = (self.progress.received - self.progress.verified) as usize;
                self.hash.update(&self.page[..used]);
                self.progress.verified = self.progress.received;
                self.page.fill(0xff);
                self.state = if self.progress.verified.is_multiple_of(SECTOR)
                    && self.progress.verified < self.release.len()
                {
                    self.checkpoint(false)
                } else {
                    State::Buffer
                };
            }
            State::Idle(_) | State::Failed(_) => return Poll::Ready(Err(Error::Order)),
        }
        Poll::Pending
    }

    fn buffer(&mut self) -> Poll<Result<Event, Error>> {
        if self.buffered == 0 {
            return self.respond(Idle::Receiving, Event::Accepted);
        }
        let n = (self.progress.received - self.progress.verified) as usize;
        let take = self.buffered.min(self.page.len() - n);
        self.page[n..n + take].copy_from_slice(&self.frame[..take]);
        self.frame.copy_within(take..self.buffered, 0);
        self.buffered -= take;
        self.progress.received += u32::try_from(take).map_err(|_| Error::Order)?;
        if n + take == self.page.len() || self.progress.received == self.release.len() {
            let offset = self.progress.verified;
            if offset == 0 {
                self.layout.check_vectors(&self.page, self.release.len())?;
            }
            self.state = if self.current.is_none() {
                // Validate the initial vectors before even committing offset zero.
                self.checkpoint(false)
            } else if offset.is_multiple_of(SECTOR) {
                State::Erase
            } else {
                State::Program
            };
        }
        Poll::Pending
    }

    fn check(&mut self, publish: bool, pos: u32) -> Poll<Result<Event, Error>> {
        let saved = self.current.ok_or(Error::Order)?.record;
        let full = publish || saved.complete;
        let goal = if full {
            self.release.len()
        } else {
            saved.offset
        };
        // The raw digest excludes erased padding. Check that padding separately
        // through the end of the last authorized erase, including unused pages.
        if pos < goal.next_multiple_of(SECTOR) {
            let mut page = [0; PAGE as usize];
            ready!(
                self.storage
                    .read(self.layout.candidate.start + pos, &mut page)
            )?;
            if pos == 0 {
                self.layout.check_vectors(&page, self.release.len())?;
            }
            let used = goal.saturating_sub(pos).min(PAGE) as usize;
            if page[used..].iter().any(|&b| b != 0xff) {
                return Poll::Ready(Err(Error::Verify));
            }
            self.hash.update(&page[..used]);
            // A checkpoint carries only SHA-256. FINISH always restarts both scans.
            if full {
                self.crc = crc_update(self.crc, &page[..used]);
            }
            self.state = State::Check {
                publish,
                pos: pos + PAGE,
            };
            return Poll::Pending;
        }
        let digest = self.digest();
        if (!publish && digest != saved.digest)
            || (full && !self.release.matches(&digest, !self.crc))
        {
            return Poll::Ready(Err(Error::Verify));
        }
        if publish {
            self.state = self.checkpoint(true);
            return Poll::Pending;
        }
        self.progress = Progress {
            received: goal,
            verified: goal,
            durable: goal,
        };
        if full {
            self.respond(Idle::Published, Event::Verified)
        } else {
            self.respond(Idle::Suspended, Event::ResumeAt(goal))
        }
    }
}
