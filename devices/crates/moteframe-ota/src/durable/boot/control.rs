//! Two independent erase units. Never infer install progress from an offset.
//! The generation is also an anti-replay fence for launch receipts. Exhaustion
//! requires external maintenance rather than silently recycling a receipt.
use super::super::{Backend, Error, Mutation, PAGE, SECTOR, Storage, log::Step};
use super::{Identity, Map};
use crate::{
    journal::{COMMIT_BYTES, COMMIT_OFFSET, COMMIT_TAG, checksum},
    word,
};
use core::task::{Poll, ready};

const MAGIC: [u8; 4] = *b"MFB4";
const BODY: usize = 128;
const _: () = assert!(BODY <= PAGE as usize && COMMIT_OFFSET == PAGE);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Kind {
    Stable = 1,
    Installing = 2,
    // A reset with this record must roll back even if a newer Trial marker
    // is unreadable. Only the live writer of Sealed may append Trial.
    Sealed = 3,
    Trial = 4,
    Promoted = 5,
    Restoring = 6,
}

impl Kind {
    // A torn peer leaves one record. Check its position in the transition
    // graph even without a predecessor. From Stable(1), a repair costs two
    // records and an abandoned install at least three. No cycle costs one.
    // Restoring can follow either Stable(1) or Installing(2) directly.
    fn valid_generation(self, generation: u32) -> bool {
        let (first, reserve) = match self {
            Self::Stable => (1, 0),
            Self::Installing => (2, 4),
            Self::Sealed => (3, 3),
            Self::Trial => (4, 2),
            Self::Promoted => (5, 1),
            Self::Restoring => (2, 1),
        };
        generation >= first
            && (self == Self::Restoring || generation != first + 1)
            && generation.checked_add(reserve).is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Record {
    pub generation: u32,
    pub kind: Kind,
    pub confirmed: Identity,
    pub pending: Option<Identity>,
}

fn put(out: &mut [u8], id: Identity) {
    out[..4].copy_from_slice(&u32::from(id.slot).to_le_bytes());
    out[4..8].copy_from_slice(&id.sequence.to_le_bytes());
    out[8..40].copy_from_slice(&id.digest);
}

fn get(raw: &[u8]) -> Result<Identity, Error> {
    let mut digest = [0; 32];
    digest.copy_from_slice(&raw[8..40]);
    let id = Identity {
        slot: u8::try_from(word(raw)).map_err(|_| Error::Dirty)?,
        sequence: word(&raw[4..]),
        digest,
    };
    if !id.valid() {
        return Err(Error::Dirty);
    }
    Ok(id)
}

impl Record {
    fn slot(self) -> usize {
        ((self.generation - 1) % 2) as usize
    }

    pub fn effective(self) -> Result<Identity, Error> {
        if self.kind == Kind::Promoted {
            self.pending.ok_or(Error::Dirty)
        } else {
            Ok(self.confirmed)
        }
    }

    fn follows(self, prior: Self) -> bool {
        use Kind::{Installing, Promoted, Restoring, Sealed, Stable, Trial};
        if prior.generation.checked_add(1) != Some(self.generation)
            || prior.effective() != Ok(self.confirmed)
        {
            return false;
        }
        match (prior.kind, self.kind) {
            (Stable | Promoted, Installing)
            | (Stable | Promoted | Installing | Sealed | Trial, Restoring)
            | (Restoring, Stable) => true,
            (Installing, Sealed) | (Sealed, Trial) | (Trial, Promoted) => {
                self.pending == prior.pending
            }
            _ => false,
        }
    }

    fn encode(self, binding: &[u8; 32]) -> [u8; BODY] {
        let mut raw = [0; BODY];
        raw[..4].copy_from_slice(&MAGIC);
        raw[4..8].copy_from_slice(&self.generation.to_le_bytes());
        raw[8] = self.kind as u8;
        raw[12..44].copy_from_slice(binding);
        put(&mut raw[44..84], self.confirmed);
        if let Some(candidate) = self.pending {
            put(&mut raw[84..124], candidate);
        }
        let sum = checksum(&raw[..124]);
        raw[124..].copy_from_slice(&sum);
        raw
    }

    fn decode(
        raw: &[u8; BODY],
        marker: &[u8],
        binding: &[u8; 32],
        slot: usize,
    ) -> Result<Option<Self>, Error> {
        if marker[4..] != COMMIT_TAG || raw[0] == 0xff {
            return Ok(None);
        }
        if raw[..4] != MAGIC
            || raw[9..12] != [0; 3]
            || raw[124..] != checksum(&raw[..124])
            || raw[124..] != marker[..4]
        {
            return Err(Error::Dirty);
        }
        if raw[12..44] != *binding {
            return Err(Error::Identity);
        }
        let kind = match raw[8] {
            1 => Kind::Stable,
            2 => Kind::Installing,
            3 => Kind::Sealed,
            4 => Kind::Trial,
            5 => Kind::Promoted,
            6 => Kind::Restoring,
            _ => return Err(Error::Dirty),
        };
        let confirmed = get(&raw[44..84])?;
        let pending = if matches!(kind, Kind::Stable | Kind::Restoring) {
            if raw[84..124] != [0; 40] {
                return Err(Error::Dirty);
            }
            None
        } else {
            let id = get(&raw[84..124])?;
            if id.slot == confirmed.slot || id.sequence <= confirmed.sequence {
                return Err(Error::Dirty);
            }
            Some(id)
        };
        let generation = word(&raw[4..]);
        let r = Self {
            generation,
            kind,
            confirmed,
            pending,
        };
        if !kind.valid_generation(generation) || r.slot() != slot {
            return Err(Error::Conflict);
        }
        Ok(Some(r))
    }
}

pub(super) struct Scan {
    pos: u32,
    dirty: bool,
    body: [u8; BODY],
    latest: Option<Record>,
}

impl Scan {
    pub const fn new() -> Self {
        Self {
            pos: 0,
            dirty: false,
            body: [0; BODY],
            latest: None,
        }
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        map: &Map<'_>,
        binding: &[u8; 32],
    ) -> Poll<Result<Option<Record>, Error>> {
        let slot = (self.pos / SECTOR) as usize;
        let i = self.pos % SECTOR;
        let mut page = [0; PAGE as usize];
        ready!(s.read(map.boot_log[slot] + i, &mut page))?;
        self.dirty |= page.iter().any(|&v| v != 0xff);
        if i == 0 {
            self.body.copy_from_slice(&page[..BODY]);
        }
        if i == COMMIT_OFFSET
            && let Some(r) = Record::decode(&self.body, &page[..COMMIT_BYTES], binding, slot)?
        {
            if let Some(other) = self.latest {
                if r.follows(other) {
                    self.latest = Some(r);
                } else if !other.follows(r) {
                    return Poll::Ready(Err(Error::Conflict));
                }
            } else {
                self.latest = Some(r);
            }
        }
        self.pos += PAGE;
        if self.pos < 2 * SECTOR {
            return Poll::Pending;
        }
        let result = if self.latest.is_none() && self.dirty {
            Err(Error::Dirty)
        } else {
            Ok(self.latest)
        };
        *self = Self::new();
        Poll::Ready(result)
    }
}

pub(super) struct Commit {
    next: Record,
    step: Step,
}
impl Commit {
    pub fn new(
        current: Option<Record>,
        kind: Kind,
        confirmed: Identity,
        pending: Option<Identity>,
    ) -> Result<Self, Error> {
        let generation = current
            .map_or(0, |r| r.generation)
            .checked_add(1)
            .ok_or(Error::Conflict)?;
        // Reserve every remaining record before any mutation. In particular,
        // a repair must be able to append Stable after writing Restoring.
        if !kind.valid_generation(generation) {
            return Err(Error::Conflict);
        }
        let next = Record {
            generation,
            kind,
            confirmed,
            pending,
        };
        if current.map_or(kind != Kind::Stable, |r| !next.follows(r)) {
            return Err(Error::Order);
        }
        Ok(Self {
            next,
            step: Step::Preflight,
        })
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        map: &Map<'_>,
        binding: &[u8; 32],
        scan: &mut Scan,
        current: Option<Record>,
    ) -> Poll<Result<Record, Error>> {
        let a = map.boot_log[self.next.slot()];
        self.step = match self.step {
            Step::Preflight => {
                if ready!(scan.poll(s, map, binding))? != current {
                    return Poll::Ready(Err(Error::Stale));
                }
                if current.is_some() {
                    Step::Erase
                } else {
                    Step::Body
                }
            }
            Step::Erase => {
                ready!(s.write(a, Mutation::Erase))?;
                Step::Body
            }
            Step::Body => {
                ready!(s.write(a, Mutation::Program(&self.next.encode(binding))))?;
                Step::Marker
            }
            Step::Marker => {
                let mut marker = [0; COMMIT_BYTES];
                marker[..4].copy_from_slice(&self.next.encode(binding)[124..]);
                marker[4..].copy_from_slice(&COMMIT_TAG);
                ready!(s.write(a + COMMIT_OFFSET, Mutation::Program(&marker)))?;
                Step::Reload
            }
            Step::Reload => {
                if ready!(scan.poll(s, map, binding))? != Some(self.next) {
                    return Poll::Ready(Err(Error::Verify));
                }
                return Poll::Ready(Ok(self.next));
            }
        };
        Poll::Pending
    }
}
