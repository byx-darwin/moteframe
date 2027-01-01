//! The shared two-sector journal framing with a distinct receive payload.
//! One I/O per tick. Only a readback of the selected record advances the cursor.
use super::{Backend, Error, Layout, Mutation, PAGE, SECTOR, Storage};
use crate::{
    journal::{COMMIT_BYTES, COMMIT_OFFSET, COMMIT_TAG, checksum},
    word,
};
use core::task::{Poll, ready};

const BODY: usize = 84;
const MAGIC: [u8; 4] = *b"MFR3";
const _: () = assert!(BODY <= PAGE as usize && COMMIT_OFFSET == PAGE);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Record {
    pub binding: [u8; 32],
    pub offset: u32,
    pub digest: [u8; 32],
    pub complete: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    slot: usize,
    generation: u32,
    pub record: Record,
}

impl Entry {
    fn body(self) -> [u8; BODY] {
        let mut b = [0; BODY];
        b[..4].copy_from_slice(&MAGIC);
        b[4..8].copy_from_slice(&self.generation.to_le_bytes());
        b[8..40].copy_from_slice(&self.record.binding);
        b[40..44].copy_from_slice(&self.record.offset.to_le_bytes());
        b[44..76].copy_from_slice(&self.record.digest);
        b[76..80].copy_from_slice(&u32::from(self.record.complete).to_le_bytes());
        let crc = checksum(&b[..80]);
        b[80..].copy_from_slice(&crc);
        b
    }

    fn marker(self) -> [u8; COMMIT_BYTES] {
        let mut m = [0; COMMIT_BYTES];
        m[..4].copy_from_slice(&self.body()[80..]);
        m[4..].copy_from_slice(&COMMIT_TAG);
        m
    }

    fn decode(slot: usize, b: &[u8; BODY], m: &[u8]) -> Result<Option<Self>, Error> {
        // The first byte is a fixed non-erased guard. In the prefix-cut
        // model an interrupted peer erase loses this guard before changing
        // any other byte, even if the entire old commit tag still survives.
        // A torn slot alone is dirty, never an invitation to start over.
        if m[4..] != COMMIT_TAG || b[0] == 0xff {
            return Ok(None);
        }
        if b[..4] != MAGIC
            || b[80..] != checksum(&b[..80])
            || b[80..] != m[..4]
            || word(&b[76..]) > 1
        {
            return Err(Error::Dirty);
        }
        let mut record = Record {
            binding: [0; 32],
            offset: word(&b[40..]),
            digest: [0; 32],
            complete: word(&b[76..]) == 1,
        };
        record.binding.copy_from_slice(&b[8..40]);
        record.digest.copy_from_slice(&b[44..76]);
        Ok(Some(Self {
            slot,
            generation: word(&b[4..]),
            record,
        }))
    }
}

pub(super) struct Scan {
    pos: u32,
    dirty: bool,
    body: [u8; BODY],
    latest: Option<Entry>,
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

    fn select(&mut self, new: Entry) -> Result<(), Error> {
        if let Some(old) = self.latest {
            // A journal pair belongs to a single admitted release until the
            // board retires it. Never undo publication using a stale peer.
            if new.record.binding != old.record.binding {
                return Err(Error::Conflict);
            }
            let delta = new.generation.wrapping_sub(old.generation);
            let (earlier, later) = match delta {
                0 if old.record == new.record => return Ok(()),
                0 | 0x8000_0000 => return Err(Error::Conflict),
                1..=0x7fff_ffff => (old, new),
                _ => (new, old),
            };
            if earlier.record.complete || earlier.record.offset > later.record.offset {
                return Err(Error::Conflict);
            }
            self.latest = Some(later);
        } else {
            self.latest = Some(new);
        }
        Ok(())
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        l: &Layout,
    ) -> Poll<Result<Option<Entry>, Error>> {
        let slot = (self.pos / SECTOR) as usize;
        let i = self.pos % SECTOR;
        let mut page = [0; PAGE as usize];
        ready!(s.read(l.journals[slot] + i, &mut page))?;
        self.dirty |= page.iter().any(|&b| b != 0xff);
        if i == 0 {
            self.body.copy_from_slice(&page[..BODY]);
        } else if i == COMMIT_OFFSET
            && let Some(entry) = Entry::decode(slot, &self.body, &page[..COMMIT_BYTES])?
        {
            self.select(entry)?;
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

#[derive(Clone, Copy)]
pub(super) enum Step {
    Preflight,
    Erase,
    Body,
    Marker,
    Reload,
}

pub(super) struct Append {
    pub next: Entry,
    step: Step,
}

impl Append {
    pub fn new(current: Option<Entry>, record: Record) -> Self {
        let (slot, generation) =
            current.map_or((0, 1), |c| (1 - c.slot, c.generation.wrapping_add(1)));
        Self {
            next: Entry {
                slot,
                generation,
                record,
            },
            step: Step::Preflight,
        }
    }

    pub fn poll<B: Backend>(
        &mut self,
        s: &mut Storage<B>,
        l: &Layout,
        scan: &mut Scan,
        current: Option<Entry>,
    ) -> Poll<Result<Entry, Error>> {
        let a = l.journals[self.next.slot];
        self.step = match self.step {
            Step::Preflight => {
                if ready!(scan.poll(s, l))? != current {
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
                ready!(s.write(a, Mutation::Program(&self.next.body())))?;
                Step::Marker
            }
            Step::Marker => {
                ready!(s.write(a + COMMIT_OFFSET, Mutation::Program(&self.next.marker())))?;
                Step::Reload
            }
            Step::Reload => {
                let selected = ready!(scan.poll(s, l))?;
                return Poll::Ready(if selected == Some(self.next) {
                    Ok(self.next)
                } else {
                    Err(Error::Verify)
                });
            }
        };
        Poll::Pending
    }
}
