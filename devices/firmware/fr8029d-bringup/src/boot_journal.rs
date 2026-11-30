//! Two-sector boot-state journal for the FR8029D layout v2 partition.
//!
//! Each sector starts with a little-endian generation, the canonical boot
//! state and their CRC-32. A separate page starts with a copy of the CRC and
//! the commit tag. The writer verifies the body before programming that page.
use core::ops::Range;

use crate::boot_policy::{BOOT_STATE_A, BOOT_STATE_B, BOOT_STATE_BYTES, BootState};
use crate::ota_policy::crc_update;

const STATE_OFFSET: usize = 4;
const CRC_OFFSET: usize = STATE_OFFSET + BOOT_STATE_BYTES;
const BODY_BYTES: usize = CRC_OFFSET + 4;
const COMMIT_OFFSET: u32 = 256;
const COMMIT_BYTES: usize = 8;
const COMMIT_TAG: [u8; 4] = *b"MFJC";
const _: () = assert!(BODY_BYTES <= COMMIT_OFFSET as usize);

/// Exclusive access to the journal sectors in physical NOR flash.
pub trait Medium {
    /// A failed flash operation.
    type Error;

    /// Read the requested bytes from flash.
    ///
    /// # Errors
    /// Returns the medium's error when the bytes could not be read.
    fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Self::Error>;

    /// Erase the 4 KiB sector at the given sector-aligned address.
    ///
    /// # Errors
    /// Returns the medium's error when an erase fails.
    fn erase(&mut self, address: u32) -> Result<(), Self::Error>;

    /// Program consecutive bytes within one 256-byte page.
    ///
    /// # Errors
    /// Returns the medium's error when a page program fails.
    fn program(&mut self, address: u32, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// A committed boot state with its journal generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    /// Generation advanced by one for each append, wrapping at 32 bits.
    pub generation: u32,
    /// The boot state persisted by this generation.
    pub state: BootState,
}

/// A journal operation could not be completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// Flash access failed.
    Medium(E),
    /// Both records are committed and their ordering or contents disagree.
    Conflict,
    /// Programmed bytes remain in a journal with no valid record.
    Dirty,
    /// The expected record differs from the latest committed record.
    Stale,
    /// Readback disagrees with the requested erase or program.
    Verify,
}

fn checksum(body: &[u8]) -> [u8; 4] {
    (!crc_update(u32::MAX, body)).to_le_bytes()
}

fn read_record<M: Medium>(medium: &mut M, address: u32) -> Result<Option<Record>, Error<M::Error>> {
    let mut body = [0; BODY_BYTES];
    medium.read(address, &mut body).map_err(Error::Medium)?;
    let mut marker = [0; COMMIT_BYTES];
    medium
        .read(address + COMMIT_OFFSET, &mut marker)
        .map_err(Error::Medium)?;
    if marker[4..] != COMMIT_TAG
        || body[CRC_OFFSET..] != marker[..4]
        || body[CRC_OFFSET..] != checksum(&body[..CRC_OFFSET])
    {
        return Ok(None);
    }
    let generation = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    Ok(BootState::decode(&body[STATE_OFFSET..CRC_OFFSET])
        .ok()
        .map(|state| Record { generation, state }))
}

fn is_erased<M: Medium>(medium: &mut M, sector: Range<u32>) -> Result<bool, Error<M::Error>> {
    let mut bytes = [0; 64];
    for address in sector.step_by(bytes.len()) {
        medium.read(address, &mut bytes).map_err(Error::Medium)?;
        if bytes.iter().any(|&byte| byte != u8::MAX) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn latest<M: Medium>(medium: &mut M) -> Result<Option<(u32, Record)>, Error<M::Error>> {
    let a = read_record(medium, BOOT_STATE_A.start)?;
    let b = read_record(medium, BOOT_STATE_B.start)?;
    match (a, b) {
        (Some(a), Some(b)) => match a.generation.wrapping_sub(b.generation) {
            0 if a == b => Ok(Some((BOOT_STATE_A.start, a))),
            0 | 0x8000_0000 => Err(Error::Conflict),
            1..=0x7fff_ffff => Ok(Some((BOOT_STATE_A.start, a))),
            _ => Ok(Some((BOOT_STATE_B.start, b))),
        },
        (Some(a), None) => Ok(Some((BOOT_STATE_A.start, a))),
        (None, Some(b)) => Ok(Some((BOOT_STATE_B.start, b))),
        (None, None) => {
            if is_erased(medium, BOOT_STATE_A)? && is_erased(medium, BOOT_STATE_B)? {
                Ok(None)
            } else {
                Err(Error::Dirty)
            }
        }
    }
}

/// Load the newest valid record, or return `None` for an erased journal.
///
/// # Errors
/// Returns an error for an unreadable medium, ambiguous ordering or a dirty
/// journal with no valid record.
pub fn load<M: Medium>(medium: &mut M) -> Result<Option<Record>, Error<M::Error>> {
    latest(medium).map(|record| record.map(|(_, record)| record))
}

/// Commit `state` to the peer sector while preserving the newest record.
///
/// Pass the latest loaded record as `expected`. Passing `None` explicitly
/// initializes both erased sectors with a first record of generation 1.
///
/// # Errors
/// Returns an error for stale expectations, ambiguous ordering, dirty initial
/// sectors, or failed flash operations and verification. If an error occurs
/// during the commit write or final readback, reload to determine the result.
pub fn append<M: Medium>(
    medium: &mut M,
    expected: Option<Record>,
    state: BootState,
) -> Result<Record, Error<M::Error>> {
    let (address, generation) = match (latest(medium)?, expected) {
        (None, None) => (BOOT_STATE_A.start, 1),
        (Some((active, current)), Some(expected)) if current == expected => {
            let peer = if active == BOOT_STATE_A.start {
                BOOT_STATE_B
            } else {
                BOOT_STATE_A
            };
            let address = peer.start;
            medium.erase(address).map_err(Error::Medium)?;
            if !is_erased(medium, peer)? {
                return Err(Error::Verify);
            }
            (address, current.generation.wrapping_add(1))
        }
        _ => return Err(Error::Stale),
    };

    let mut body = [0; BODY_BYTES];
    body[..STATE_OFFSET].copy_from_slice(&generation.to_le_bytes());
    body[STATE_OFFSET..CRC_OFFSET].copy_from_slice(&state.encode());
    let crc = checksum(&body[..CRC_OFFSET]);
    body[CRC_OFFSET..].copy_from_slice(&crc);
    medium.program(address, &body).map_err(Error::Medium)?;
    let mut readback = [0; BODY_BYTES];
    medium.read(address, &mut readback).map_err(Error::Medium)?;
    if readback != body {
        return Err(Error::Verify);
    }

    let mut marker = [0; COMMIT_BYTES];
    marker[..4].copy_from_slice(&crc);
    marker[4..].copy_from_slice(&COMMIT_TAG);
    medium
        .program(address + COMMIT_OFFSET, &marker)
        .map_err(Error::Medium)?;
    let committed = Record { generation, state };
    if read_record(medium, address)? != Some(committed) {
        return Err(Error::Verify);
    }
    Ok(committed)
}

#[cfg(test)]
mod tests {
    use super::{CRC_OFFSET, Error, Medium, Record, append, load};
    use crate::boot_policy::{BOOT_STATE_A, BOOT_STATE_B, BootState, Image, Slot};
    use crate::ota_policy::crc_update;

    const PAGE: usize = 256;
    const SECTOR: usize = 4096;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Fault {
        PowerLoss,
        Read,
    }

    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Operation {
        Erase,
        Program,
    }

    #[derive(Clone)]
    struct Flash {
        bytes: [u8; 2 * SECTOR],
        cut: Option<(Operation, u32, usize, bool)>,
        read_fault: Option<u32>,
    }

    impl Flash {
        fn empty() -> Self {
            Self {
                bytes: [u8::MAX; 2 * SECTOR],
                cut: None,
                read_fault: None,
            }
        }

        fn prefix(
            &self,
            operation: Operation,
            address: u32,
            len: usize,
        ) -> (usize, Result<(), Fault>) {
            match self.cut {
                Some((kind, target, count, fail)) if operation == kind && address == target => (
                    count.min(len),
                    if fail { Err(Fault::PowerLoss) } else { Ok(()) },
                ),
                _ => (len, Ok(())),
            }
        }

        fn index(address: u32) -> usize {
            (address - BOOT_STATE_A.start) as usize
        }

        fn set_generation(&mut self, address: u32, generation: u32) {
            let start = Self::index(address);
            let body_end = start + CRC_OFFSET;
            self.bytes[start..start + 4].copy_from_slice(&generation.to_le_bytes());
            let crc = !crc_update(u32::MAX, &self.bytes[start..body_end]);
            self.bytes[body_end..body_end + 4].copy_from_slice(&crc.to_le_bytes());
            self.bytes[start + PAGE..start + PAGE + 4].copy_from_slice(&crc.to_le_bytes());
        }
    }

    impl Medium for Flash {
        type Error = Fault;

        fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Fault> {
            if self.read_fault == Some(address) {
                return Err(Fault::Read);
            }
            let start = Self::index(address);
            bytes.copy_from_slice(&self.bytes[start..start + bytes.len()]);
            Ok(())
        }

        fn erase(&mut self, address: u32) -> Result<(), Fault> {
            let start = Self::index(address);
            assert!(start.is_multiple_of(SECTOR));
            let (count, result) = self.prefix(Operation::Erase, address, SECTOR);
            self.bytes[start..start + count].fill(u8::MAX);
            result
        }

        fn program(&mut self, address: u32, bytes: &[u8]) -> Result<(), Fault> {
            let start = Self::index(address);
            assert!(start % PAGE + bytes.len() <= PAGE);
            let (count, result) = self.prefix(Operation::Program, address, bytes.len());
            for (target, &source) in self.bytes[start..start + count].iter_mut().zip(bytes) {
                assert_eq!(*target & source, source);
                *target &= source;
            }
            result
        }
    }

    fn state(slot: Slot, tag: u8) -> BootState {
        let Ok(image) = Image::new(slot, 512, [tag; 32]) else {
            panic!("invalid test image");
        };
        BootState::new(image)
    }

    fn seeded() -> (Flash, Record, Record) {
        let mut flash = Flash::empty();
        let first_state = state(Slot::A, 1);
        let next_state = state(Slot::B, 2);
        let first = Record {
            generation: 1,
            state: first_state,
        };
        let next = Record {
            generation: 2,
            state: next_state,
        };
        assert_eq!(append(&mut flash, None, first_state), Ok(first));
        assert_eq!(append(&mut flash, Some(first), next_state), Ok(next));
        (flash, first, next)
    }

    #[test]
    fn initializes_empty_flash_and_alternates_sectors() {
        assert_eq!(load(&mut Flash::empty()), Ok(None));
        let (mut flash, first, next) = seeded();
        assert_eq!(load(&mut flash), Ok(Some(next)));
        flash.bytes[SECTOR + PAGE..SECTOR + PAGE + 8].fill(0xff);
        assert_eq!(load(&mut flash), Ok(Some(first)));
    }

    #[test]
    #[allow(
        clippy::unwrap_used,
        reason = "A failed model operation must fail the test"
    )]
    fn a_persisted_attempt_falls_back_until_the_running_trial_confirms() {
        use crate::boot_policy::BootAction;

        let mut flash = Flash::empty();
        let stable = state(Slot::A, 1);
        let candidate = state(Slot::B, 2).confirmed();
        let first = append(&mut flash, None, stable).unwrap();
        let pending = append(&mut flash, Some(first), stable.stage(candidate).unwrap()).unwrap();
        let BootAction::PersistAttempt { state: trying, .. } = pending.state.boot_action() else {
            panic!("expected one trial boot");
        };
        let attempt = append(&mut flash, Some(pending), trying).unwrap();

        let after_reset = load(&mut flash).unwrap().unwrap();
        assert_eq!(after_reset, attempt);
        assert_eq!(
            after_reset.state.boot_action(),
            BootAction::BootConfirmed(stable.confirmed())
        );
        assert!(after_reset.state.confirm(Slot::A).is_err());

        let confirmed = trying.confirm(Slot::B).unwrap();
        append(&mut flash, Some(attempt), confirmed).unwrap();
        assert_eq!(
            load(&mut flash).unwrap().unwrap().state.boot_action(),
            BootAction::BootConfirmed(candidate)
        );
    }

    #[test]
    fn dirty_initial_flash_remains_untouched() {
        let mut flash = Flash::empty();
        flash.bytes[2 * SECTOR - 1] = 0;
        let original = flash.bytes;
        assert_eq!(load(&mut flash), Err(Error::Dirty));
        assert_eq!(
            append(&mut flash, None, state(Slot::A, 1)),
            Err(Error::Dirty)
        );
        assert_eq!(flash.bytes, original);
    }

    #[test]
    fn append_requires_the_current_state_and_generation() {
        let (mut flash, first, next) = seeded();
        let original = flash.bytes;
        for expected in [
            None,
            Some(first),
            Some(Record {
                state: first.state,
                ..next
            }),
        ] {
            assert_eq!(append(&mut flash, expected, first.state), Err(Error::Stale));
            assert_eq!(flash.bytes, original);
        }
    }

    #[test]
    fn read_fault_cannot_be_treated_as_an_invalid_copy() {
        let (mut flash, first, next) = seeded();
        let original = flash.bytes;
        flash.read_fault = Some(BOOT_STATE_B.start + 256);
        assert_eq!(load(&mut flash), Err(Error::Medium(Fault::Read)));
        assert_eq!(
            append(&mut flash, Some(next), first.state),
            Err(Error::Medium(Fault::Read))
        );
        assert_eq!(flash.bytes, original);
    }

    #[test]
    fn read_error_during_preflight_blocks_the_update() {
        let mut flash = Flash::empty();
        let first = Record {
            generation: 1,
            state: state(Slot::A, 1),
        };
        assert_eq!(append(&mut flash, None, first.state), Ok(first));
        let original = flash.bytes;
        flash.read_fault = Some(BOOT_STATE_B.start);
        assert_eq!(load(&mut flash), Err(Error::Medium(Fault::Read)));
        assert_eq!(
            append(&mut flash, Some(first), state(Slot::B, 2)),
            Err(Error::Medium(Fault::Read))
        );
        assert_eq!(flash.bytes, original);
    }

    #[test]
    fn rejects_conflicting_generations_without_writing() {
        let (flash, first, next) = seeded();
        for generation in [1, 0x8000_0001] {
            let mut flash = flash.clone();
            flash.set_generation(BOOT_STATE_B.start, generation);
            let original = flash.bytes;
            assert_eq!(load(&mut flash), Err(Error::Conflict));
            assert_eq!(
                append(&mut flash, Some(first), next.state),
                Err(Error::Conflict)
            );
            assert_eq!(flash.bytes, original);
        }
    }

    #[test]
    fn latest_generation_orders_across_wraparound() {
        let (mut flash, first, next) = seeded();
        flash.set_generation(BOOT_STATE_A.start, u32::MAX - 1);
        flash.set_generation(BOOT_STATE_B.start, u32::MAX);
        let latest = Record {
            generation: u32::MAX,
            ..next
        };
        assert_eq!(load(&mut flash), Ok(Some(latest)));
        let wrapped = Record {
            generation: 0,
            ..first
        };
        assert_eq!(append(&mut flash, Some(latest), wrapped.state), Ok(wrapped));
        assert_eq!(load(&mut flash), Ok(Some(wrapped)));
    }

    #[test]
    fn rejects_corrupted_generation_or_image_digest_even_with_commit_tag() {
        let (flash, first, _) = seeded();
        for offset in [0, 16] {
            let mut flash = flash.clone();
            flash.bytes[SECTOR + offset] ^= 1;
            assert_eq!(load(&mut flash), Ok(Some(first)));
        }
    }

    #[test]
    fn interrupted_writes_preserve_the_latest_committed_peer() {
        let (flash, _, next) = seeded();
        let wanted = state(Slot::A, 3);
        for (operation, address, count) in [
            (Operation::Erase, BOOT_STATE_A.start, 17),
            (Operation::Program, BOOT_STATE_A.start, 17),
            (Operation::Program, BOOT_STATE_A.start + 256, 2),
        ] {
            for fail in [true, false] {
                let mut cut = flash.clone();
                cut.cut = Some((operation, address, count, fail));
                let expected = if fail {
                    Error::Medium(Fault::PowerLoss)
                } else {
                    Error::Verify
                };
                assert_eq!(append(&mut cut, Some(next), wanted), Err(expected));
                if operation == Operation::Program && address == BOOT_STATE_A.start {
                    assert_eq!(cut.bytes[PAGE..PAGE + 8], [u8::MAX; 8]);
                }
                cut.cut = None;
                assert_eq!(load(&mut cut), Ok(Some(next)));
                assert_eq!(
                    append(&mut cut, Some(next), wanted),
                    Ok(Record {
                        generation: 3,
                        state: wanted
                    })
                );
            }
        }
    }
}
