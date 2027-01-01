//! Admission for a pinned raw image linked for a single execution address.
use core::{fmt, ops::Range};
use sha2::{Digest, Sha256};

use super::{Backend, Error, PAGE, SECTOR};
use crate::word;

/// Absolute byte addresses, half-open ranges. The board also enforces its
/// protection map in [`Backend::permits`]. There is no default partition map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Mapped NOR aperture with one canonical address per byte.
    pub flash: Range<u32>,
    /// End of the protected boot prefix, including any secondary loader.
    pub boot_end: u32,
    /// Read-only execution window. The candidate will never execute in place.
    pub active: Range<u32>,
    /// Exclusive download area. Whole erase sectors only.
    pub candidate: Range<u32>,
    /// Two independent receive journal sectors, separate from install state.
    pub journals: [u32; 2],
    /// Application SRAM, including the initial top-of-stack boundary.
    pub ram: Range<u32>,
    /// Size of the Cortex-M vector table at the start of the raw image.
    pub vector_bytes: u32,
}

/// A board-approved release. Obtain it again for each new receiver.
/// Only the board may pin metadata. BEGIN, CRC, peer offset and the local
/// journal are insufficient to authorize a release.
#[derive(Clone, Copy)]
pub struct Release {
    identity: [u8; 32],
    sequence: u32,
    origin: u32,
    image: [u8; 40],
}

impl fmt::Debug for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Release")
            .field("length", &self.len())
            .finish_non_exhaustive()
    }
}

impl Release {
    /// Pin trusted release identity (class/layout/runtime/role), sequence,
    /// linked vector address and exact unpadded-length [`crate::manifest`].
    /// This constructor performs no authentication. Never use packet fields
    /// directly. Perform expensive signature checks outside the polling loop.
    #[must_use]
    pub const fn pinned(identity: [u8; 32], sequence: u32, origin: u32, image: [u8; 40]) -> Self {
        Self {
            identity,
            sequence,
            origin,
            image,
        }
    }

    /// Verify MFU1 against current board policy, binding its signed layout
    /// to the execution address assigned to that layout by trusted firmware.
    /// MFU1 has no raw address field. Never take the mapping from a peer.
    ///
    /// # Errors
    /// Rejects incompatible metadata, old sequences or invalid signatures.
    #[cfg(feature = "release-auth")]
    pub fn signed(
        proof: &crate::release::Envelope,
        policy: &crate::release::Policy,
        key: &p256::ecdsa::VerifyingKey,
        origin: u32,
    ) -> Result<Self, crate::release::AdmissionError> {
        let verified = proof.verify(policy, key)?;
        Ok(Self::from_verified(&verified, origin))
    }

    #[cfg(feature = "release-auth")]
    pub(super) fn from_verified(verified: &crate::release::ReleaseManifest, origin: u32) -> Self {
        let body = verified.encode();
        let mut image = [0; 40];
        image.copy_from_slice(&body[32..]);
        Self::pinned(
            Sha256::digest(body).into(),
            verified.sequence(),
            origin,
            image,
        )
    }

    pub(super) fn len(self) -> u32 {
        word(&self.image)
    }

    pub(super) fn matches(self, hash: &[u8; 32], crc: u32) -> bool {
        self.image[8..] == *hash && word(&self.image[4..]) == crc
    }

    pub(super) fn binding(self, l: &Layout) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"moteframe-ota/receive/v1");
        h.update(self.identity);
        h.update(self.image);
        for value in [
            self.sequence,
            self.origin,
            l.flash.start,
            l.flash.end,
            l.boot_end,
            l.active.start,
            l.active.end,
            l.candidate.start,
            l.candidate.end,
            l.journals[0],
            l.journals[1],
            l.ram.start,
            l.ram.end,
            l.vector_bytes,
        ] {
            h.update(value.to_le_bytes());
        }
        h.finalize().into()
    }
}

fn overlaps(x: &Range<u32>, y: &Range<u32>) -> bool {
    x.start < y.end && y.start < x.end
}

impl Layout {
    pub(super) fn validate(&self, release: Release, floor: u32) -> Result<(), Error> {
        let boot = self.flash.start..self.boot_end;
        let sector = |start: u32| Ok(start..start.checked_add(SECTOR).ok_or(Error::Layout)?);
        let a = sector(self.journals[0])?;
        let b = sector(self.journals[1])?;
        let areas = [&boot, &self.active, &self.candidate, &a, &b];
        if self.ram.is_empty()
            || overlaps(&self.ram, &self.flash)
            || !(8..=PAGE).contains(&self.vector_bytes)
            || !self.vector_bytes.is_multiple_of(4)
            || areas.iter().enumerate().any(|(i, r)| {
                r.is_empty()
                    || r.start < self.flash.start
                    || r.end > self.flash.end
                    || !r.start.is_multiple_of(SECTOR)
                    || !r.end.is_multiple_of(SECTOR)
                    || areas[..i].iter().any(|s| overlaps(s, r))
            })
        {
            return Err(Error::Layout);
        }
        let size = release.len();
        if release.sequence <= floor
            || release.origin != self.active.start
            || release.identity == [0; 32]
            || release.identity == [0xff; 32]
        {
            return Err(Error::Identity);
        }
        let erase = size.checked_next_multiple_of(SECTOR).ok_or(Error::Layout)?;
        if size < self.vector_bytes + 2
            || size > self.active.end - self.active.start
            || erase > self.candidate.end - self.candidate.start
        {
            return Err(Error::Layout);
        }
        Ok(())
    }

    pub(super) fn permitted(&self, backend: &impl Backend) -> bool {
        backend.permits(self.candidate.clone())
            && self
                .journals
                .into_iter()
                .all(|a| backend.permits(a..a + SECTOR))
    }

    pub(super) fn check_vectors(
        &self,
        page: &[u8; PAGE as usize],
        length: u32,
    ) -> Result<(), Error> {
        let stack = word(page);
        let handlers = &page[4..self.vector_bytes as usize];
        if !stack.is_multiple_of(8)
            || stack <= self.ram.start
            || stack > self.ram.end
            || word(handlers) == 0
            || handlers
                .as_chunks::<4>()
                .0
                .iter()
                .map(|x| word(x))
                .any(|entry| {
                    entry != 0
                        && (entry & 1 == 0
                            || !(self.active.start + self.vector_bytes
                                ..self.active.start + length - 1)
                                .contains(&(entry & !1)))
                })
        {
            return Err(Error::Vectors);
        }
        Ok(())
    }
}
