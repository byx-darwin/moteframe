//! FR8029D layout v2 image and boot-state policy. Flash ranges are physical
//! and end-exclusive. The caller owns persistent writes and CPU handoff.
use core::ops::Range;

use sha2::{Digest, Sha256};

/// Boot supervisor at the ROM-selected application offset.
pub const SUPERVISOR: Range<u32> = 0x2000..0x6000;
/// First XIP application slot, ending before the SDK `FlashEnv` partition.
pub const SLOT_A: Range<u32> = SUPERVISOR.end..0x3c000;
/// Second XIP application slot, starting after `FlashEnv` and configuration.
pub const SLOT_B: Range<u32> = 0x42000..0x78000;
/// First persistent boot-state erase sector.
pub const BOOT_STATE_A: Range<u32> = 0x7c000..0x7d000;
/// Second persistent boot-state erase sector.
pub const BOOT_STATE_B: Range<u32> = BOOT_STATE_A.end..0x7e000;
/// Length of the canonical boot-state payload before storage framing.
pub const BOOT_STATE_BYTES: usize = 80;

const XIP_BASE: u32 = 0x1000_0000;
const SRAM_FLOOR: u32 = 0x2000_3000;
const SRAM_END: u32 = 0x2001_8000;
const VECTOR_TABLE_BYTES: u32 = 320;
const THUMB_HALFWORD_BYTES: u32 = 2;
pub(crate) const MIN_IMAGE_BYTES: u32 = VECTOR_TABLE_BYTES + THUMB_HALFWORD_BYTES;
const MAGIC: &[u8; 4] = b"MFB2";
const HEADER_BYTES: usize = 8;
const IMAGE_FIELDS_BYTES: usize = 36;

/// An application linked for one fixed XIP address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Slot {
    /// Application slot A.
    A = 1,
    /// Application slot B.
    B = 2,
}

impl Slot {
    /// The physical range occupied by this application partition.
    #[must_use]
    pub const fn physical_range(self) -> Range<u32> {
        match self {
            Self::A => SLOT_A,
            Self::B => SLOT_B,
        }
    }

    /// The mapped address of this application's vector table.
    #[must_use]
    pub const fn xip_address(self) -> u32 {
        XIP_BASE + self.physical_range().start
    }

    /// Whether an image at the start of the slot fits the full vector table
    /// and at least one Thumb halfword within the partition.
    #[must_use]
    pub const fn contains_image(self, length: u32) -> bool {
        let range = self.physical_range();
        length >= MIN_IMAGE_BYTES && length <= range.end - range.start
    }

    fn decode(value: u8) -> Result<Self, BootStateError> {
        match value {
            1 => Ok(Self::A),
            2 => Ok(Self::B),
            _ => Err(BootStateError::InvalidRecord),
        }
    }
}

/// A malformed image descriptor or an image that failed verification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageError {
    /// Image length is out of bounds or differs from the recorded length.
    Length,
    /// Initial MSP is misaligned or outside application SRAM.
    StackPointer,
    /// Reset vector lacks the Thumb bit or points outside the image's code range.
    ResetVector,
    /// The SHA-256 of the observed raw image differs from trusted metadata.
    Digest,
}

/// Slot-bound metadata for the raw image, including its vector table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image {
    slot: Slot,
    length: u32,
    sha256: [u8; 32],
}

impl Image {
    /// Describe the exact installed bytes expected in `slot`.
    ///
    /// # Errors
    /// Returns [`ImageError::Length`] if the descriptor cannot fit the slot.
    pub const fn new(slot: Slot, length: u32, sha256: [u8; 32]) -> Result<Self, ImageError> {
        if !slot.contains_image(length) {
            return Err(ImageError::Length);
        }
        Ok(Self {
            slot,
            length,
            sha256,
        })
    }

    /// Slot reserved for these bytes.
    #[must_use]
    pub const fn slot(self) -> Slot {
        self.slot
    }

    /// Number of raw image bytes covered by the digest.
    #[must_use]
    pub const fn length(self) -> u32 {
        self.length
    }

    /// Expected SHA-256 of the raw image bytes.
    #[must_use]
    pub const fn sha256(self) -> [u8; 32] {
        self.sha256
    }

    /// Validate the initial MSP and the Thumb reset vector for this slot.
    ///
    /// # Errors
    /// Rejects stack addresses outside aligned application SRAM and reset
    /// addresses that lack the Thumb bit or leave the recorded image range.
    pub const fn validate_vectors(
        self,
        initial_sp: u32,
        reset_vector: u32,
    ) -> Result<(), ImageError> {
        if !initial_sp.is_multiple_of(8) || initial_sp <= SRAM_FLOOR || initial_sp > SRAM_END {
            return Err(ImageError::StackPointer);
        }
        let reset = reset_vector & !1;
        let start = self.slot.xip_address();
        if reset_vector & 1 == 0
            || reset < start + VECTOR_TABLE_BYTES
            || reset > start + self.length - THUMB_HALFWORD_BYTES
        {
            return Err(ImageError::ResetVector);
        }
        Ok(())
    }

    /// Check the length, initial vectors and SHA-256 of a slot readback.
    /// Check each image before attempting to launch it.
    ///
    /// # Errors
    /// Returns the first failed check.
    pub fn verify(self, raw: &[u8]) -> Result<(), ImageError> {
        if u32::try_from(raw.len()) != Ok(self.length) {
            return Err(ImageError::Length);
        }
        let initial_sp = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let reset_vector = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        self.validate_vectors(initial_sp, reset_vector)?;
        let digest: [u8; 32] = Sha256::digest(raw).into();
        if digest != self.sha256 {
            return Err(ImageError::Digest);
        }
        Ok(())
    }

    fn encode(self, fields: &mut [u8]) {
        fields[..4].copy_from_slice(&self.length.to_le_bytes());
        fields[4..].copy_from_slice(&self.sha256);
    }

    fn decode(slot: u8, fields: &[u8]) -> Result<Self, BootStateError> {
        let slot = Slot::decode(slot)?;
        let length = u32::from_le_bytes([fields[0], fields[1], fields[2], fields[3]]);
        let mut sha256 = [0; 32];
        sha256.copy_from_slice(&fields[4..]);
        Self::new(slot, length, sha256).map_err(BootStateError::InvalidImage)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum TrialPhase {
    Pending = 1,
    Attempted = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Candidate {
    image: Image,
    phase: TrialPhase,
}

/// There is no safe state transition or metadata record for this operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootStateError {
    /// Boot-state payload absent, malformed or unsupported.
    InvalidRecord,
    /// An image descriptor in the record is invalid.
    InvalidImage(ImageError),
    /// Candidate and confirmed image occupy the same slot.
    SameSlot,
    /// No persisted trial attempt can be confirmed.
    NoAttemptedTrial,
    /// The executing slot differs from the attempted candidate.
    WrongRunningSlot,
}

/// Confirmed image and, optionally, a candidate with one permitted attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootState {
    confirmed: Image,
    candidate: Option<Candidate>,
}

/// The next boot step after loading a valid persisted [`BootState`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootAction {
    /// Verify and boot the confirmed image.
    BootConfirmed(Image),
    /// Verify the trial and durably store its attempt before handing off.
    PersistAttempt {
        /// The attempted record to commit before launching `trial`.
        state: BootState,
        /// The candidate awaiting its one launch.
        trial: Image,
        /// The confirmed image to verify and use if the trial cannot start.
        fallback: Image,
    },
}

impl BootState {
    /// Provision a stable record from an explicitly known, verified image.
    #[must_use]
    pub const fn new(confirmed: Image) -> Self {
        Self {
            confirmed,
            candidate: None,
        }
    }

    /// The image to retain until a candidate has confirmed successfully.
    #[must_use]
    pub const fn confirmed(self) -> Image {
        self.confirmed
    }

    /// Prepare a pending record for a newly installed and verified candidate.
    /// The caller must preserve the confirmed slot and persist this record.
    ///
    /// # Errors
    /// Returns [`BootStateError::SameSlot`] if the candidate overlaps the
    /// confirmed image.
    pub fn stage(self, candidate: Image) -> Result<Self, BootStateError> {
        if candidate.slot == self.confirmed.slot {
            return Err(BootStateError::SameSlot);
        }
        Ok(Self {
            confirmed: self.confirmed,
            candidate: Some(Candidate {
                image: candidate,
                phase: TrialPhase::Pending,
            }),
        })
    }

    /// Decide which verified image may be started. Proceed with a trial only
    /// after its attempted record has been committed. On an uncertain commit,
    /// keep the confirmed image as the only permitted launch for this boot.
    #[must_use]
    pub const fn boot_action(self) -> BootAction {
        match self.candidate {
            Some(Candidate {
                image,
                phase: TrialPhase::Pending,
            }) => BootAction::PersistAttempt {
                state: Self {
                    confirmed: self.confirmed,
                    candidate: Some(Candidate {
                        image,
                        phase: TrialPhase::Attempted,
                    }),
                },
                trial: image,
                fallback: self.confirmed,
            },
            _ => BootAction::BootConfirmed(self.confirmed),
        }
    }

    /// Promote the trial after the executing application verifies its health.
    /// The caller supplies the actual executing slot and persists the result.
    ///
    /// # Errors
    /// Requires a persisted attempted record and the exact candidate slot.
    pub fn confirm(self, running_slot: Slot) -> Result<Self, BootStateError> {
        let Some(Candidate {
            image,
            phase: TrialPhase::Attempted,
        }) = self.candidate
        else {
            return Err(BootStateError::NoAttemptedTrial);
        };
        if image.slot != running_slot {
            return Err(BootStateError::WrongRunningSlot);
        }
        Ok(Self::new(image))
    }

    /// Serialize the record for the caller's CRC-protected snapshot store.
    #[must_use]
    pub fn encode(self) -> [u8; BOOT_STATE_BYTES] {
        let mut bytes = [0; BOOT_STATE_BYTES];
        let (header, fields) = bytes.split_at_mut(HEADER_BYTES);
        let (confirmed, candidate) = fields.split_at_mut(IMAGE_FIELDS_BYTES);
        header[..4].copy_from_slice(MAGIC);
        header[4] = self.confirmed.slot as u8;
        self.confirmed.encode(confirmed);
        if let Some(trial) = self.candidate {
            header[5] = trial.image.slot as u8;
            header[6] = trial.phase as u8;
            trial.image.encode(candidate);
        }
        bytes
    }

    /// Decode a payload from a validated snapshot. Its fixed-size header holds
    /// the magic, confirmed slot, candidate slot, phase and a zero reserved
    /// byte. Each image field contains a little-endian length and 32-byte
    /// digest. Absent candidate fields use zero bytes.
    ///
    /// # Errors
    /// Rejects malformed, missing, unsupported or same-slot records.
    pub fn decode(bytes: &[u8]) -> Result<Self, BootStateError> {
        if bytes.len() != BOOT_STATE_BYTES || &bytes[..4] != MAGIC || bytes[7] != 0 {
            return Err(BootStateError::InvalidRecord);
        }
        let (header, fields) = bytes.split_at(HEADER_BYTES);
        let (confirmed, candidate) = fields.split_at(IMAGE_FIELDS_BYTES);
        let confirmed = Image::decode(header[4], confirmed)?;
        let phase = match header[6] {
            0 if header[5] == 0 && candidate.iter().all(|&byte| byte == 0) => {
                return Ok(Self::new(confirmed));
            }
            1 => TrialPhase::Pending,
            2 => TrialPhase::Attempted,
            _ => return Err(BootStateError::InvalidRecord),
        };
        let image = Image::decode(header[5], candidate)?;
        if image.slot == confirmed.slot {
            return Err(BootStateError::SameSlot);
        }
        Ok(Self {
            confirmed,
            candidate: Some(Candidate { image, phase }),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn image(slot: Slot) -> Image {
        let digest = match slot {
            Slot::A => [0x0a; 32],
            Slot::B => [0x0b; 32],
        };
        Image::new(slot, 512, digest).unwrap()
    }

    fn trial_attempt(pending: BootState) -> BootState {
        match pending.boot_action() {
            BootAction::PersistAttempt { state, .. } => state,
            action @ BootAction::BootConfirmed(_) => {
                panic!("expected a commit before the trial, got {action:?}")
            }
        }
    }

    #[test]
    fn pending_trial_requires_a_durable_attempt() {
        let a = image(Slot::A);
        let b = image(Slot::B);
        let stable = BootState::new(a);
        assert_eq!(stable.boot_action(), BootAction::BootConfirmed(a));

        let pending = stable.stage(b).unwrap();
        let encoded = pending.encode();
        let BootAction::PersistAttempt {
            state: attempted,
            trial,
            fallback,
        } = BootState::decode(&encoded).unwrap().boot_action()
        else {
            panic!("pending must require a state commit before launch");
        };
        assert_eq!(trial, b);
        assert_eq!(fallback, a);
        assert_ne!(attempted.encode(), encoded);
        assert_eq!(pending.encode(), encoded);
        assert_eq!(
            pending.confirm(Slot::B),
            Err(BootStateError::NoAttemptedTrial)
        );
    }

    #[test]
    fn reset_after_attempt_selects_confirmed_image() {
        let a = image(Slot::A);
        let pending = BootState::new(a).stage(image(Slot::B)).unwrap();
        let committed = trial_attempt(pending).encode();
        let recovered = BootState::decode(&committed).unwrap();
        assert_eq!(recovered.boot_action(), BootAction::BootConfirmed(a));
        assert_eq!(
            recovered.confirm(Slot::A),
            Err(BootStateError::WrongRunningSlot)
        );
    }

    #[test]
    fn confirmed_trial_remains_selected_after_reset_and_can_stage_the_other_slot() {
        let a = image(Slot::A);
        let b = image(Slot::B);
        let pending = BootState::new(a).stage(b).unwrap();
        let confirmed = trial_attempt(pending).confirm(Slot::B).unwrap().encode();
        let stable = BootState::decode(&confirmed).unwrap();
        assert_eq!(stable.confirmed(), b);
        assert_eq!(stable.boot_action(), BootAction::BootConfirmed(b));
        assert_eq!(
            stable.confirm(Slot::B),
            Err(BootStateError::NoAttemptedTrial)
        );
        assert_eq!(
            stable.stage(a).unwrap().boot_action(),
            BootAction::PersistAttempt {
                state: trial_attempt(stable.stage(a).unwrap()),
                trial: a,
                fallback: b,
            }
        );
    }

    #[test]
    fn rejects_same_slot_and_malformed_records() {
        let a = image(Slot::A);
        let b = image(Slot::B);
        assert_eq!(BootState::new(a).stage(a), Err(BootStateError::SameSlot));
        let pending = BootState::new(a).stage(b).unwrap().encode();
        for (index, value) in [(0, 0), (4, 3), (5, 0), (6, 3), (7, 1)] {
            let mut malformed = pending;
            malformed[index] = value;
            assert_eq!(
                BootState::decode(&malformed),
                Err(BootStateError::InvalidRecord)
            );
        }

        let mut overlap = pending;
        overlap[5] = 1;
        assert_eq!(BootState::decode(&overlap), Err(BootStateError::SameSlot));

        let mut too_long = pending;
        too_long[44..48].copy_from_slice(&0x3_6001u32.to_le_bytes());
        assert_eq!(
            BootState::decode(&too_long),
            Err(BootStateError::InvalidImage(ImageError::Length))
        );

        let mut no_candidate = BootState::new(a).encode();
        no_candidate[48] = 1;
        assert_eq!(
            BootState::decode(&no_candidate),
            Err(BootStateError::InvalidRecord)
        );
    }

    #[test]
    fn empty_erased_or_partial_record_never_selects_a_slot() {
        for bytes in [
            &[][..],
            &[0xff; BOOT_STATE_BYTES],
            &[0; BOOT_STATE_BYTES],
            &BootState::new(image(Slot::B)).encode()[..79],
            &[0; BOOT_STATE_BYTES + 1],
        ] {
            assert_eq!(BootState::decode(bytes), Err(BootStateError::InvalidRecord));
        }
    }

    #[test]
    fn persisted_bytes_are_canonical_little_endian() {
        let a = Image::new(Slot::A, 0x0001_0203, [0xa5; 32]).unwrap();
        let b = Image::new(Slot::B, 0x0003_0405, [0x5a; 32]).unwrap();
        let mut expected = [0u8; BOOT_STATE_BYTES];
        expected[..12].copy_from_slice(b"MFB2\x01\x02\x01\x00\x03\x02\x01\x00");
        expected[12..44].fill(0xa5);
        expected[44..48].copy_from_slice(&[0x05, 0x04, 0x03, 0]);
        expected[48..80].fill(0x5a);
        let pending = BootState::new(a).stage(b).unwrap();
        assert_eq!(pending.encode(), expected);
        assert_eq!(BootState::decode(&expected), Ok(pending));
        expected[6] = 2;
        assert_eq!(trial_attempt(pending).encode(), expected);
    }

    #[test]
    fn physical_slots_bound_images_without_overlapping_configuration() {
        assert_eq!(SUPERVISOR, 0x2000..0x6000);
        assert_eq!(BOOT_STATE_A, 0x7c000..0x7d000);
        assert_eq!(BOOT_STATE_B, 0x7d000..0x7e000);
        for (slot, range, address) in [
            (Slot::A, 0x6000..0x3c000, 0x1000_6000),
            (Slot::B, 0x42000..0x78000, 0x1004_2000),
        ] {
            assert_eq!(slot.physical_range(), range);
            assert_eq!(slot.xip_address(), address);
            for length in [322, 0x3_6000] {
                assert!(slot.contains_image(length));
            }
            for length in [0, 321, 0x3_6001, u32::MAX] {
                assert!(!slot.contains_image(length));
                assert_eq!(Image::new(slot, length, [0; 32]), Err(ImageError::Length));
            }
        }
    }

    #[test]
    fn checks_initial_stack_and_slot_specific_thumb_reset() {
        let a = image(Slot::A);
        assert_eq!(a.validate_vectors(0x2000_3008, 0x1000_6141), Ok(()));
        assert_eq!(a.validate_vectors(0x2001_8000, 0x1000_61ff), Ok(()));
        for stack in [0, 0x2000_3000, 0x2000_3004, 0x2001_8008] {
            assert_eq!(
                a.validate_vectors(stack, 0x1000_6141),
                Err(ImageError::StackPointer)
            );
        }
        for reset in [0x6001, 0x1000_613f, 0x1000_6140, 0x1000_6201, 0x1004_2141] {
            assert_eq!(
                a.validate_vectors(0x2000_3008, reset),
                Err(ImageError::ResetVector)
            );
        }
    }

    #[test]
    fn verifies_digest_over_exact_image_and_rejects_wrong_link_address() {
        let mut raw = [0u8; 324];
        raw[..8].copy_from_slice(b"\x00\x80\x00\x20\x41\x21\x04\x10");
        let digest: [u8; 32] = Sha256::digest(raw).into();
        let b = Image::new(Slot::B, 324, digest).unwrap();
        assert_eq!(b.length(), 324);
        assert_eq!(b.slot(), Slot::B);
        assert_eq!(b.sha256(), digest);
        assert_eq!(b.verify(&raw), Ok(()));
        assert_eq!(b.verify(&raw[..323]), Err(ImageError::Length));
        let a = Image::new(Slot::A, 324, digest).unwrap();
        assert_eq!(a.verify(&raw), Err(ImageError::ResetVector));
        raw[323] = 1;
        assert_eq!(b.verify(&raw), Err(ImageError::Digest));
    }
}
