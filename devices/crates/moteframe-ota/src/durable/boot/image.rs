//! Bounded image checks and sector reconciliation. The page scratch is
//! reused for comparison and programming. No whole-sector buffer is needed.
use super::super::{Backend, Error, Layout, Mutation, PAGE, Release, SECTOR, Storage};
use super::{Entry, Identity, Map, Trust};
use crate::{
    crc_update,
    release::{ENVELOPE_BYTES, Envelope},
    word,
};
use core::task::{Poll, ready};
use sha2::{Digest, Sha256};

pub(super) fn authenticate<B: Backend>(
    s: &mut Storage<B>,
    map: &Map<'_>,
    trust: Trust<'_>,
    id: Identity,
) -> Poll<Result<Release, Error>> {
    let mut proof = [0; ENVELOPE_BYTES];
    ready!(s.read(map.proofs[usize::from(id.slot)], &mut proof))?;
    let prior = (id == trust.confirmed).then_some(id.slot);
    let signed = Envelope::from_bytes(proof)
        .verify_bound(trust.policy, trust.key, prior)
        .map_err(|_| Error::Identity)?;
    if Identity::from_manifest(&signed) != id {
        return Poll::Ready(Err(Error::Identity));
    }
    let r = Release::from_verified(&signed, map.active.start);
    // New releases must also pass the exact stage 3 admission checks.
    if prior.is_none() {
        map.receiver(id.slot)?
            .validate(r, trust.confirmed.sequence)?;
    }
    if r.len() < map.vector_bytes + 2 || r.len() > map.active.end - map.active.start {
        return Poll::Ready(Err(Error::Layout));
    }
    Poll::Ready(Ok(r))
}

pub(super) struct Check {
    pos: u32,
    hash: Sha256,
    crc: u32,
    entry: Option<Entry>,
}

impl Check {
    pub fn new() -> Self {
        Self {
            pos: 0,
            hash: Sha256::new(),
            crc: u32::MAX,
            entry: None,
        }
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        map: &Map<'_>,
        layout: &Layout,
        r: Release,
        active: bool,
    ) -> Poll<Result<(Entry, [u8; 32]), Error>> {
        // A shortened candidate may have retired sectors past its last
        // erase. In the execution window that *entire* tail must be erased.
        let (base, limit) = if active {
            (map.active.start, map.active.end - map.active.start)
        } else {
            (layout.candidate.start, r.len().next_multiple_of(SECTOR))
        };
        let mut page = [0; PAGE as usize];
        ready!(s.read(base + self.pos, &mut page))?;
        if self.pos == 0 {
            layout.check_vectors(&page, r.len())?;
            let missing = page[..map.vector_bytes as usize]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .any(|(i, v)| map.required & (1u64 << i) != 0 && word(v) == 0);
            if word(&page) != map.initial_msp || missing {
                return Poll::Ready(Err(Error::Vectors));
            }
            self.entry = Some(Entry {
                vtor: map.active.start,
                msp: word(&page),
                reset: word(&page[4..]),
            });
        }
        let used = r.len().saturating_sub(self.pos).min(PAGE) as usize;
        if page[used..].iter().any(|&b| b != 0xff) {
            return Poll::Ready(Err(Error::Verify));
        }
        self.hash.update(&page[..used]);
        self.crc = crc_update(self.crc, &page[..used]);
        self.pos += PAGE;
        if self.pos < limit {
            return Poll::Pending;
        }
        let digest = core::mem::take(&mut self.hash).finalize().into();
        if !r.matches(&digest, !self.crc) {
            return Poll::Ready(Err(Error::Verify));
        }
        Poll::Ready(Ok((self.entry.ok_or(Error::Order)?, digest)))
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Desired,
    Compare,
    Erase,
    Reload,
    Program,
}

pub(super) struct CopyImage {
    phase: Phase,
    pos: u32,
}

impl CopyImage {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Desired,
            pos: 0,
        }
    }

    // Synthesize the erased tail, ignoring retired copy sectors.
    fn desired<B: Backend>(
        &self,
        s: &mut Storage<B>,
        l: &Layout,
        len: u32,
        page: &mut [u8; PAGE as usize],
    ) -> Poll<Result<(), Error>> {
        page.fill(0xff);
        let n = len.saturating_sub(self.pos).min(PAGE) as usize;
        if n != 0 {
            ready!(s.read(l.candidate.start + self.pos, &mut page[..n]))?;
        }
        Poll::Ready(Ok(()))
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        l: &Layout,
        len: u32,
        page: &mut [u8; PAGE as usize],
    ) -> Poll<Result<(), Error>> {
        let at = l.active.start + self.pos;
        match self.phase {
            Phase::Desired => {
                ready!(self.desired(s, l, len, page))?;
                self.phase = Phase::Compare;
            }
            Phase::Compare => {
                let mut active = [0; PAGE as usize];
                ready!(s.read(at, &mut active))?;
                if active == *page {
                    self.pos += PAGE;
                    self.phase = Phase::Desired;
                } else {
                    self.pos -= self.pos % SECTOR;
                    self.phase = Phase::Erase;
                }
            }
            Phase::Erase => {
                ready!(s.write(at, Mutation::Erase))?;
                self.phase = Phase::Reload;
            }
            Phase::Reload => {
                ready!(self.desired(s, l, len, page))?;
                self.phase = Phase::Program;
            }
            Phase::Program => {
                if page.iter().any(|&b| b != 0xff) {
                    ready!(s.write(at, Mutation::Program(page)))?;
                }
                self.pos += PAGE;
                self.phase = if self.pos.is_multiple_of(SECTOR) {
                    Phase::Desired
                } else {
                    Phase::Reload
                };
            }
        }
        if self.pos == l.active.end - l.active.start {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }
}
