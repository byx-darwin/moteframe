//! Synchronous fault model over private RAM only. No hardware adapter, erase
//! opcode, DMA or ROM entry. A caller must supply both a verified profile and
//! an explicit writable subrange of a synthetic image. Treat this image as
//! durable across simulated resets. Never reconstruct it to clear doubt.
use super::Identification;
use core::{fmt, ops::Range};
mod window;
pub use window::{Block, Budget, Edge, Uart, Window};

/// One command class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A single sector.
    Erase,
    /// At most the remaining bytes of one page.
    Program,
}

/// Absolute address and exact byte count of one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Operation charged against the maintenance budget.
    pub kind: Kind,
    /// First affected XIP address.
    pub address: u32,
    /// Bytes affected, without rounding or padding.
    pub len: u32,
}

/// A whole transfer. Source bytes remain borrowed until the plan ends.
pub enum Request<'a> {
    /// Nonempty absolute half-open sector-aligned range.
    Erase(Range<u32>),
    /// Absolute start and unpadded data. Never implicitly erases.
    Program(u32, &'a [u8]),
}

impl fmt::Debug for Request<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Erase(r) => f.debug_tuple("Erase").field(r).finish(),
            Self::Program(a, b) => f.debug_tuple("Program").field(a).field(&b.len()).finish(),
        }
    }
}

/// One synthetic fault at the next command boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Device ready, cache coherent, no injected fault.
    None,
    /// WIP still set before issue.
    Busy,
    /// Protection or latch state no longer matches before issue.
    Status,
    /// Power lost after this many changed/processed bytes of the command.
    /// Includes zero and the full length before acknowledgement.
    PowerCut(u32),
    /// Completion lost after dispatch, possibly all bytes changed.
    Timeout,
    /// Cache invalidation failed before readback.
    Cache,
    /// Flip a bit at this zero-based byte within the command before verify.
    Corrupt(u32),
}

/// A definite preflight refusal or a persistent unknown outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Invalid region, transfer, capacity or protected intersection.
    Denied,
    /// Erase would require widening or truncating the requested span.
    Alignment,
    /// Programming would have to turn a zero bit back to one.
    NeedsErase,
    /// No safe maintenance window.
    Blocked(Block),
    /// Busy or unexpected status before dispatch.
    NotReady,
    /// Fault position is outside the next command.
    Injection,
    /// The first suspect command and cause, retained even if bytes look correct.
    Uncertain(Span, Fault),
    /// Plan has already delivered its final verified command.
    Finished,
}

/// One private sector window. No mutable view, clone or reset of a suspect
/// medium. A new image represents a different fixture.
pub struct Image<const N: usize> {
    bytes: [u8; N],
    base: u32,
    grant: Range<u32>,
    issued: u64,
    doubt: Option<(Span, Fault)>,
}

impl<const N: usize> fmt::Debug for Image<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("base", &self.base)
            .field("length", &N)
            .field("grant", &self.grant)
            .field("issued", &self.issued)
            .field("doubt", &self.doubt)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> Image<N> {
    /// Start with zeroes so programming ones requires an explicit erase.
    /// The absolute, half-open grant is checked in full at every admission.
    #[must_use]
    pub const fn new(base: u32, grant: Range<u32>) -> Self {
        Self {
            bytes: [0; N],
            base,
            grant,
            issued: 0,
            doubt: None,
        }
    }

    /// Forensic view including unverified bytes. Never implies valid content.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Saturating count of issued simulated commands, including failures.
    #[must_use]
    pub fn issued(&self) -> u64 {
        self.issued
    }

    /// Preflight the whole request, including every proposed bit transition.
    /// Runs in O(request bytes + exclusions) outside time-critical work.
    /// Dropping a plan between steps leaves only its verified prefix unless
    /// an uncertain result was latched on the medium.
    /// # Errors
    /// Reject suspect media, invalid grants, alignment and NOR violations
    /// before issuing any part of the request.
    pub fn begin<'a>(
        &'a mut self,
        id: Identification<'_>,
        request: Request<'a>,
    ) -> Result<Plan<'a, N>, Error> {
        if let Some((span, why)) = self.doubt {
            return Err(Error::Uncertain(span, why));
        }
        let g = id.geometry();
        let bytes = u32::try_from(N).map_err(|_| Error::Denied)?;
        let top = self.base.checked_add(bytes).ok_or(Error::Denied)?;
        let grant = &self.grant;
        if !self.base.is_multiple_of(g.sector)
            || !bytes.is_multiple_of(g.sector)
            || self.base < super::BASE
            || top > super::BASE + g.capacity
            || grant.is_empty()
            || grant.start < self.base
            || grant.end > top
            || id.offset(grant.start, grant.end - grant.start).is_err()
        {
            return Err(Error::Denied);
        }
        let (start, end, source, unit) = match request {
            Request::Erase(r) => {
                if !r.start.is_multiple_of(g.sector) || !r.end.is_multiple_of(g.sector) {
                    return Err(Error::Alignment);
                }
                (r.start, r.end, None, g.sector)
            }
            Request::Program(start, data) => {
                let size = u32::try_from(data.len()).map_err(|_| Error::Denied)?;
                (
                    start,
                    start.checked_add(size).ok_or(Error::Denied)?,
                    Some(data),
                    g.page,
                )
            }
        };
        if start >= end || start < grant.start || end > grant.end {
            return Err(Error::Denied);
        }
        if let Some(data) = source {
            let old = &self.bytes[(start - self.base) as usize..(end - self.base) as usize];
            if old.iter().zip(data).any(|(a, b)| a & b != *b) {
                return Err(Error::NeedsErase);
            }
        }
        Ok(Plan {
            image: self,
            source,
            start,
            end,
            unit,
            done: 0,
        })
    }
}

/// Exclusive, synchronous transfer. No outstanding command between calls.
/// A pre-issue refusal consumes no bytes and can be reconsidered explicitly
/// after service. Uncertain commands permanently isolate this medium.
pub struct Plan<'a, const N: usize> {
    image: &'a mut Image<N>,
    source: Option<&'a [u8]>,
    start: u32,
    end: u32,
    unit: u32,
    done: u32,
}

impl<const N: usize> fmt::Debug for Plan<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("start", &self.start)
            .field("end", &self.end)
            .field("verified", &self.done)
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

impl<const N: usize> Plan<'_, N> {
    /// Number of consecutive bytes confirmed by fresh comparisons.
    #[must_use]
    pub fn verified(&self) -> u32 {
        self.done
    }

    /// True only after the final comparison succeeds.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.done == self.end - self.start
    }

    /// Charge the cumulative service gap, then issue and verify at most one
    /// command. Cut positions model a possible prefix, never an atomicity or
    /// physical ordering guarantee.
    /// # Errors
    /// Refuse before issue, or latch uncertainty before returning from any
    /// post-issue failure. No automatic retry, skip or implicit recovery.
    pub fn step(&mut self, window: &mut Window, fault: Fault) -> Result<Span, Error> {
        if let Some((span, why)) = self.image.doubt {
            return Err(Error::Uncertain(span, why));
        }
        if self.complete() {
            return Err(Error::Finished);
        }
        let address = self.start + self.done;
        let len = (self.end - address).min(self.unit - address % self.unit);
        let kind = if self.source.is_some() {
            Kind::Program
        } else {
            Kind::Erase
        };
        let span = Span { kind, address, len };
        let written = match fault {
            Fault::Busy | Fault::Status => return Err(Error::NotReady),
            Fault::PowerCut(k) if k > len => return Err(Error::Injection),
            Fault::Corrupt(k) if k >= len => return Err(Error::Injection),
            Fault::PowerCut(k) => k,
            _ => len,
        };
        window.charge(kind).map_err(Error::Blocked)?;
        self.image.issued = self.image.issued.saturating_add(1);
        self.image.doubt = Some((span, fault));
        let offset = (address - self.image.base) as usize;
        let dst = &mut self.image.bytes[offset..offset + len as usize];
        let src = self
            .source
            .map(|s| &s[self.done as usize..(self.done + len) as usize]);
        let prefix = &mut dst[..written as usize];
        if let Some(data) = src {
            prefix.copy_from_slice(&data[..written as usize]);
        } else {
            prefix.fill(0xff);
        }
        match fault {
            Fault::PowerCut(_) | Fault::Timeout | Fault::Cache => {
                return Err(Error::Uncertain(span, fault));
            }
            Fault::Corrupt(i) => dst[i as usize] ^= 1,
            _ => {}
        }
        let matches = match src {
            Some(data) => dst == data,
            None => dst.iter().all(|b| *b == 0xff),
        };
        if !matches {
            return Err(Error::Uncertain(span, fault));
        }
        self.image.doubt = None;
        self.done += len;
        Ok(span)
    }
}
