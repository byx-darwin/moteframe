//! Layout-v2 boot journal for the FR8029D board. Its sectors and payload encoding
//! remain fixed so previously provisioned supervisors can read every generation.
use crate::boot_policy::{BOOT_STATE_A, BOOT_STATE_B, BOOT_STATE_BYTES, BootState};
pub use journal::{Error, Medium};
use moteframe_ota::journal::{self, Codec, Journal};

/// A committed boot state with its journal generation.
pub type Record = journal::Record<BootState>;
#[cfg(test)]
const CRC_OFFSET: usize = 4 + BOOT_STATE_BYTES;
#[derive(Clone, Copy)]
struct BootCodec;
impl Codec for BootCodec {
    type State = BootState;
    fn encode(&self, state: BootState, out: &mut [u8]) {
        out.copy_from_slice(&state.encode());
    }
    fn decode(&self, payload: &[u8]) -> Option<BootState> {
        BootState::decode(payload).ok()
    }
}
const JOURNAL: Journal<BootCodec, { 8 + BOOT_STATE_BYTES }> =
    match Journal::new(BOOT_STATE_A.start, BOOT_STATE_B.start, BootCodec) {
        Some(journal) => journal,
        None => panic!("invalid board journal sectors"),
    };

/// Load the most recent complete state, or return None for two erased sectors.
///
/// # Errors
/// Reports an unreadable, dirty or ambiguous journal.
pub fn load<M: Medium>(medium: &mut M) -> Result<Option<Record>, Error<M::Error>> {
    JOURNAL.load(medium)
}

/// Commit to the peer of the latest generation after checking the expectation.
///
/// # Errors
/// Reports conflicts, stale expectations, storage faults and readback failures.
pub fn append<M: Medium>(
    medium: &mut M,
    expected: Option<Record>,
    state: BootState,
) -> Result<Record, Error<M::Error>> {
    JOURNAL.append(medium, expected, state)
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
        let original = flash.bytes;
        assert_eq!(
            append(&mut flash, Some(latest), next.state),
            Err(Error::Stale)
        );
        assert_eq!(flash.bytes, original);
        let successor = Record {
            generation: 1,
            ..next
        };
        assert_eq!(append(&mut flash, Some(wrapped), next.state), Ok(successor));
        assert_eq!(load(&mut flash), Ok(Some(successor)));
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
