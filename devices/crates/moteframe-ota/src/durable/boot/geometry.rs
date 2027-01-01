//! Canonical physical map and board-supplied trust boundaries.
use super::super::{Error, Layout, PAGE, SECTOR};
use crate::release::{Policy, ReleaseManifest};
use core::{fmt, ops::Range};
use p256::ecdsa::VerifyingKey;
use sha2::{Digest, Sha256};

/// Physical addresses in a single canonical aperture. Nothing outside the
/// active range and the two boot log sectors is writable by the loader.
/// All NOR spans are nonempty, disjoint and sector-aligned, including gaps
/// explicitly listed as reserved. Unlisted gaps are inaccessible too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map<'a> {
    /// Entire modeled NOR. The first sector is reserved for the ROM contract.
    pub flash: Range<u32>,
    /// Protected secondary loader after that sector. Never an install target.
    pub loader: Range<u32>,
    /// Sole execution range. Both signed images link here.
    pub active: Range<u32>,
    /// Full-size copies indexed by signed logical slot 0 or 1.
    pub copies: [Range<u32>; 2],
    /// Stage 3 receive journal. Read-only for this loader.
    pub receive_log: [u32; 2],
    /// Independent installation journal. One erase sector per address.
    pub boot_log: [u32; 2],
    /// Immutable signed MFU1 envelopes. One sector per copy, at offset zero.
    pub proofs: [u32; 2],
    /// Extra protected ranges, in canonical order chosen by the board.
    pub reserved: &'a [Range<u32>],
    /// Available application SRAM. Must not alias flash.
    pub ram: Range<u32>,
    /// Exact initial stack value, including the allowed top boundary.
    pub initial_msp: u32,
    /// Byte count from MSP through the last IRQ vector, at most one page.
    pub vector_bytes: u32,
    /// Required nonzero handlers by vector number. Include Reset, NMI and
    /// `HardFault`. All populated handlers must be Thumb entries in the payload.
    pub required: u64,
}

fn overlaps(a: &Range<u32>, b: &Range<u32>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Map<'_> {
    fn regions(&self) -> Result<[Range<u32>; 11], Error> {
        let sector = |a: u32| Ok(a..a.checked_add(SECTOR).ok_or(Error::Layout)?);
        Ok([
            self.flash.start..self.loader.start,
            self.loader.clone(),
            self.active.clone(),
            self.copies[0].clone(),
            self.copies[1].clone(),
            sector(self.receive_log[0])?,
            sector(self.receive_log[1])?,
            sector(self.boot_log[0])?,
            sector(self.boot_log[1])?,
            sector(self.proofs[0])?,
            sector(self.proofs[1])?,
        ])
    }

    pub(super) fn validate(&self) -> Result<[u8; 32], Error> {
        if self.ram.is_empty()
            || overlaps(&self.flash, &self.ram)
            || self.initial_msp <= self.ram.start
            || self.initial_msp > self.ram.end
            || !self.initial_msp.is_multiple_of(8)
            || !(16..=PAGE).contains(&self.vector_bytes)
            || !self.vector_bytes.is_multiple_of(4)
            || self.required & 15 != 14
            || self
                .required
                .checked_shr(self.vector_bytes / 4)
                .unwrap_or(0)
                != 0
            || self.reserved.len() > 32
        {
            return Err(Error::Layout);
        }
        let spans = self.regions()?;
        let all = || spans.iter().chain(self.reserved);
        let mut h = Sha256::new();
        h.update(b"moteframe-ota/boot/v1");
        for (i, r) in all().enumerate() {
            if r.is_empty()
                || r.start < self.flash.start
                || r.end > self.flash.end
                || !r.start.is_multiple_of(SECTOR)
                || !r.end.is_multiple_of(SECTOR)
                || all().take(i).any(|s| overlaps(r, s))
            {
                return Err(Error::Layout);
            }
            h.update(r.start.to_le_bytes());
            h.update(r.end.to_le_bytes());
        }
        if self
            .copies
            .iter()
            .any(|r| r.end - r.start != self.active.end - self.active.start)
        {
            return Err(Error::Layout);
        }
        for v in [
            self.flash.end,
            self.ram.start,
            self.ram.end,
            self.initial_msp,
            self.vector_bytes,
        ] {
            h.update(v.to_le_bytes());
        }
        h.update(self.required.to_le_bytes());
        Ok(h.finalize().into())
    }

    /// Derive the exact stage 3 binding. The board must separately ensure
    /// the slot is inactive and its release and erase grant are current.
    ///
    /// # Errors
    /// Reject invalid geometry or a logical slot other than 0 or 1.
    pub fn receiver(&self, slot: u8) -> Result<Layout, Error> {
        self.validate()?;
        let candidate = self
            .copies
            .get(usize::from(slot))
            .ok_or(Error::Layout)?
            .clone();
        Ok(Layout {
            flash: self.flash.clone(),
            boot_end: self.loader.end,
            active: self.active.clone(),
            candidate,
            journals: self.receive_log,
            ram: self.ram.clone(),
            vector_bytes: self.vector_bytes,
        })
    }
}

/// SHA-256 of the exact canonical MFU1 body plus its slot and sequence.
/// This value is a name, not evidence that an envelope has been verified.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub(super) slot: u8,
    pub(super) sequence: u32,
    pub(super) digest: [u8; 32],
}

impl Identity {
    /// Identify independently trusted metadata. Never pin a network or
    /// journal value without an external trust decision.
    #[must_use]
    pub fn from_manifest(m: &ReleaseManifest) -> Self {
        Self {
            slot: m.target().slot,
            sequence: m.sequence(),
            digest: Sha256::digest(m.encode()).into(),
        }
    }
    /// Board-owned logical copy number.
    #[must_use]
    pub const fn slot(self) -> u8 {
        self.slot
    }
    /// Signed monotonic release sequence.
    #[must_use]
    pub const fn sequence(self) -> u32 {
        self.sequence
    }
    /// Canonical manifest digest for persistence in a separate trust store.
    #[must_use]
    pub const fn digest(self) -> [u8; 32] {
        self.digest
    }
    pub(super) fn valid(self) -> bool {
        self.slot < 2 && self.sequence != 0 && self.digest != [0; 32] && self.digest != [0xff; 32]
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

/// External prerequisites for the offline handoff. These are assertions of
/// independently established facts, never instructions to enable protection.
/// Real ROM entry, locking and controller reconciliation are not implemented.
#[derive(Debug, Clone, Copy)]
pub struct Preconditions {
    /// ROM started an authenticated, immutable loader under a known ABI.
    pub authenticated_loader: bool,
    /// Hardware enforces prefix and boot-state ownership, including reset.
    pub protected_state: bool,
    /// No alias, DMA, peer or outstanding command can change the snapshot.
    pub exclusive_medium: bool,
}

/// Trusted input freshly provided on every entry. A signed candidate alone
/// is insufficient. Installation also requires a separate explicit request.
#[derive(Clone, Copy)]
pub struct Trust<'a> {
    /// Board policy with immutable class/layout mapping and monotonic floor.
    pub policy: &'a Policy,
    /// Provisioned release verification key.
    pub key: &'a VerifyingKey,
    /// Exact externally confirmed release, including its logical slot.
    pub confirmed: Identity,
    /// Independently authorized next release, if still authorized.
    pub approved: Option<Identity>,
    /// Evidence available before this entry may touch media.
    pub prerequisites: Preconditions,
}

impl fmt::Debug for Trust<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trust").finish_non_exhaustive()
    }
}

impl Trust<'_> {
    pub(super) fn validate(self) -> Result<(), Error> {
        let p = self.prerequisites;
        if !p.authenticated_loader || !p.protected_state || !p.exclusive_medium {
            return Err(Error::Revoked);
        }
        if !self.confirmed.valid()
            || self.confirmed.sequence != self.policy.current_sequence
            || self.policy.inactive_slot != 1 - self.confirmed.slot
            || self.approved.is_some_and(|id| {
                !id.valid()
                    || id.slot != self.policy.inactive_slot
                    || id.sequence <= self.confirmed.sequence
            })
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
}
