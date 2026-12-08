//! Signed journal codec and bounded decisions for a single trial boot.
use core::task::Poll;

use crate::ab_layout::{
    CLASS, IDENTITY_BYTES, IDENTITY_OFFSET, JOURNAL, LAYOUT_VERSION, LinkedIdentity,
    MIN_IMAGE_BYTES, Role, Runtime, SECTOR_BYTES, Slot, read_identity, validate_vectors,
};
use moteframe_ota::{
    Error, ImageScan, Medium,
    journal::{self as common, Codec, Journal},
    release::{
        Envelope, MANIFEST_BYTES, Policy, ReleaseManifest, Role as SignedRole,
        Runtime as SignedRuntime, Target,
    },
};
use p256::ecdsa::VerifyingKey;

use super::{AppBinding, PAGE};

// All canonical fields from byte 22 onward, except for three fixed zero bytes,
// plus the original signature. Class, layout and protocol tag are constant.
const PROOF_BYTES: usize = 111;
const STATE_BYTES: usize = 8 + 2 * PROOF_BYTES;
const BODY_BYTES: usize = 8 + STATE_BYTES;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Proof([u8; PROOF_BYTES]);

impl Proof {
    pub(super) fn pack(release: &ReleaseManifest, proof: &Envelope) -> Option<Self> {
        let mut bytes = [0; PROOF_BYTES];
        let body = release.encode();
        bytes[..3].copy_from_slice(&body[22..25]);
        bytes[3..47].copy_from_slice(&body[28..]);
        bytes[47..].copy_from_slice(&proof.encode()[MANIFEST_BYTES..]);
        Self::decode(bytes)
    }

    fn decode(bytes: [u8; PROOF_BYTES]) -> Option<Self> {
        if !matches!(bytes[0], 1 | 2) || !matches!(bytes[1], 1 | 2) || !matches!(bytes[2], 1 | 2) {
            return None;
        }
        let proof = Self(bytes);
        (proof.sequence() != 0 && proof.slot().fits(proof.length())).then_some(proof)
    }

    pub(super) fn pin(self) -> [u8; 40] {
        let mut pin = [0; 40];
        pin.copy_from_slice(&self.0[7..47]);
        pin
    }

    pub(super) fn length(self) -> u32 {
        word(&self.0[7..])
    }

    pub(super) fn sequence(self) -> u32 {
        word(&self.0[3..])
    }

    pub(super) fn slot(self) -> Slot {
        if self.0[2] == 1 { Slot::A } else { Slot::B }
    }

    pub(super) fn runtime(self) -> SignedRuntime {
        if self.0[0] == 1 {
            SignedRuntime::BareMetal
        } else {
            SignedRuntime::FreeRtos
        }
    }

    pub(super) fn identity(self) -> LinkedIdentity {
        LinkedIdentity {
            runtime: if self.0[0] == 1 {
                Runtime::BareMetal
            } else {
                Runtime::FreeRtos
            },
            role: if self.0[1] == 1 {
                Role::Peripheral
            } else {
                Role::Dual
            },
            release: self.sequence(),
        }
    }

    pub(super) fn envelope(self) -> Result<Envelope, Error> {
        let role = match self.identity().role {
            Role::Peripheral => SignedRole::Peripheral,
            Role::Dual => SignedRole::DualRole,
        };
        let target = Target {
            class: CLASS,
            layout: LAYOUT_VERSION,
            runtime: self.runtime(),
            role,
            slot: self.slot() as u8,
        };
        let release = ReleaseManifest::new(target, self.sequence(), self.pin())
            .map_err(|_| Error::Invalid)?;
        let mut signature = [0; 64];
        signature.copy_from_slice(&self.0[47..]);
        Ok(Envelope::new(release.encode(), signature))
    }

    pub(super) fn verify(self, key: &VerifyingKey) -> Result<(), Error> {
        self.envelope()?
            .verify(&policy(self.slot(), self.runtime(), 0), key)
            .map(|_| ())
            .map_err(|_| Error::Invalid)
    }
}

pub(super) fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

pub(super) fn policy(slot: Slot, runtime: SignedRuntime, current_sequence: u32) -> Policy {
    let area = slot.range();
    Policy {
        class: CLASS,
        layout: LAYOUT_VERSION,
        runtime,
        inactive_slot: slot as u8,
        roles: [true; 2],
        current_sequence,
        image_length: MIN_IMAGE_BYTES..=area.end - area.start,
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum State {
    Stable(Proof),
    Pending { confirmed: Proof, trial: Proof },
    Attempted { confirmed: Proof, trial: Proof },
}

#[derive(Clone, Copy)]
struct StateCodec;

impl Codec for StateCodec {
    type State = State;

    fn encode(&self, state: State, bytes: &mut [u8]) {
        let (phase, confirmed, trial) = match state {
            State::Stable(image) => (0, image, None),
            State::Pending { confirmed, trial } => (1, confirmed, Some(trial)),
            State::Attempted { confirmed, trial } => (2, confirmed, Some(trial)),
        };
        bytes.fill(0);
        bytes[..5].copy_from_slice(b"DPBJ\x01");
        bytes[5] = phase;
        bytes[8..8 + PROOF_BYTES].copy_from_slice(&confirmed.0);
        if let Some(trial) = trial {
            bytes[8 + PROOF_BYTES..].copy_from_slice(&trial.0);
        }
    }

    fn decode(&self, bytes: &[u8]) -> Option<State> {
        if bytes.len() != STATE_BYTES || &bytes[..5] != b"DPBJ\x01" || bytes[6..8] != [0; 2] {
            return None;
        }
        let (confirmed, trial) = bytes[8..].split_at(PROOF_BYTES);
        let confirmed = Proof::decode(confirmed.try_into().ok()?)?;
        if bytes[5] == 0 && trial.iter().all(|byte| *byte == 0) {
            return Some(State::Stable(confirmed));
        }
        let trial = Proof::decode(trial.try_into().ok()?)?;
        if trial.slot() == confirmed.slot()
            || trial.runtime() != confirmed.runtime()
            || trial.sequence() <= confirmed.sequence()
        {
            return None;
        }
        match bytes[5] {
            1 => Some(State::Pending { confirmed, trial }),
            2 => Some(State::Attempted { confirmed, trial }),
            _ => None,
        }
    }
}

pub(super) type JournalRecord = common::Record<State>;

pub(super) struct JournalAccess<'a, M> {
    media: &'a mut M,
    state: Journal<StateCodec, BODY_BYTES>,
}

struct Sectors<'a, M>(&'a mut M);

impl<M: Medium> common::Medium for Sectors<'_, M> {
    type Error = Error;

    fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Error> {
        if !JOURNAL
            .iter()
            .any(|r| r.contains(&address) && bytes.len() <= (r.end - address) as usize)
        {
            return Err(Error::Invalid);
        }
        self.0.read(address, bytes)
    }

    fn erase(&mut self, address: u32) -> Result<(), Error> {
        if !JOURNAL.iter().any(|r| r.start == address) {
            return Err(Error::Invalid);
        }
        self.0.erase(address)
    }

    fn program(&mut self, address: u32, bytes: &[u8]) -> Result<(), Error> {
        if !JOURNAL.iter().any(|r| {
            (address == r.start && bytes.len() == BODY_BYTES)
                || (address == r.start + PAGE as u32 && bytes.len() == 8)
        }) {
            return Err(Error::Invalid);
        }
        self.0.program(address, bytes)
    }
}

fn map_journal_error(error: common::Error<Error>) -> Error {
    match error {
        common::Error::Medium(error) => error,
        common::Error::Stale => Error::Pending,
        common::Error::Verify => Error::Media,
        common::Error::Conflict | common::Error::Dirty => Error::Invalid,
    }
}

pub(super) fn journal<M: Medium>(media: &mut M) -> Result<JournalAccess<'_, M>, Error> {
    let state =
        Journal::new(JOURNAL[0].start, JOURNAL[1].start, StateCodec).ok_or(Error::Invalid)?;
    Ok(JournalAccess { media, state })
}

impl<M: Medium> JournalAccess<'_, M> {
    pub(super) fn append(
        &mut self,
        before: Option<JournalRecord>,
        after: State,
    ) -> Result<JournalRecord, Error> {
        self.state
            .append(&mut Sectors(self.media), before, after)
            .map_err(map_journal_error)
    }
}

pub(super) fn load(media: &mut impl Medium) -> Result<JournalRecord, Error> {
    let journal = journal(media)?;
    journal
        .state
        .load(&mut Sectors(journal.media))
        .map_err(map_journal_error)?
        .ok_or(Error::Invalid)
}

/// Read and verify the confirmed release in an offline NOR capture.
///
/// # Errors
/// Rejects pending trials, unreadable storage, invalid signatures and changed
/// application bytes. This procedure does not update the boot journal.
#[cfg(feature = "ab-tools")]
pub fn inspect_confirmed_release(
    media: &mut impl Medium,
    key: &VerifyingKey,
) -> Result<(Slot, [u8; MANIFEST_BYTES]), Error> {
    let State::Stable(proof) = load(media)?.state else {
        return Err(Error::Pending);
    };
    let release = proof
        .envelope()?
        .verify(&policy(proof.slot(), proof.runtime(), 0), key)
        .map_err(|_| Error::Invalid)?;
    check_image_bytes(media, proof)?;
    Ok((proof.slot(), release.encode()))
}

/// Verify the signed release and journal sequence of one offline rollback.
///
/// Use full captures from before the update and after the fallback settled.
/// The intermediate capture only needs the journal that recorded the attempt.
/// Compare retained regions and live watchdog evidence separately. This
/// procedure performs no NOR writes.
///
/// # Errors
/// Rejects missing or unrelated journal transitions, invalid signatures,
/// changed images or a trial other than the expected release.
#[cfg(feature = "ab-tools")]
pub fn inspect_rollback(
    before: &mut impl Medium,
    attempted: &mut impl Medium,
    after: &mut impl Medium,
    running: Slot,
    expected_trial: &[u8; MANIFEST_BYTES],
    key: &VerifyingKey,
) -> Result<(), Error> {
    let baseline = load(before)?;
    let attempt = load(attempted)?;
    let settled = load(after)?;
    let (State::Stable(original), State::Attempted { confirmed, trial }, State::Stable(restored)) =
        (baseline.state, attempt.state, settled.state)
    else {
        return Err(Error::Invalid);
    };
    // FINISH commits Pending, the supervisor commits Attempted before handoff,
    // and the next boot settles back to a Stable copy of the original proof.
    if original.slot() != running
        || confirmed != original
        || restored != original
        || attempt.generation != baseline.generation.wrapping_add(2)
        || settled.generation != attempt.generation.wrapping_add(1)
        || trial.envelope()?.encode()[..MANIFEST_BYTES] != *expected_trial
    {
        return Err(Error::Invalid);
    }
    checked_image(before, key, original)?;
    check_image_bytes(after, restored)?;
    // The supervisor checks this signed image before appending Attempted.
    // Confirm the same complete image still exists in the abandoned slot.
    checked_image(after, key, trial)
}

/// Recheck the durable A/B state before giving the idle radio to Central.
///
/// Call after finishing the trial boot checks and retiring the maintenance link.
/// The board checks NOR readiness and protection separately. This read-only
/// check verifies the current journal and the linked identity.
///
/// # Errors
/// Rejects unsettled installs, unreadable storage, invalid signatures or a
/// confirmed identity that does not match the executing dual-role image.
pub fn verify_central_handoff(
    media: &mut impl Medium,
    running_vtor: u32,
    key: &VerifyingKey,
) -> Result<(), Error> {
    let State::Stable(proof) = load(media)?.state else {
        return Err(Error::Pending);
    };
    let slot = proof.slot();
    let identity = proof.identity();
    if slot.xip_start() != running_vtor || identity.role != Role::Dual {
        return Err(Error::Invalid);
    }
    let mut linked = [0; IDENTITY_BYTES];
    media.read(slot.range().start + IDENTITY_OFFSET as u32, &mut linked)?;
    if read_identity(slot, &linked) != Some(identity) {
        return Err(Error::Invalid);
    }
    proof.verify(key)
}

pub(super) fn read_image_step(
    scan: &mut ImageScan,
    medium: &mut impl Medium,
    proof: Proof,
    page: &mut [u8; PAGE],
    binding: Option<AppBinding<'_>>,
) -> Poll<Result<(), Error>> {
    let offset = scan.offset();
    let len = proof.length();
    let slot = proof.slot();
    let used = scan.read_page(medium, slot.range().start, len, page)?;
    if offset == 0 && !validate_vectors(slot, len, page) {
        return Poll::Ready(Err(Error::Invalid));
    }
    if offset == PAGE as u32 {
        let index = IDENTITY_OFFSET - PAGE;
        if read_identity(slot, &page[index..index + IDENTITY_BYTES]) != Some(proof.identity())
            || binding.is_some_and(|binding| !binding.matches(page))
        {
            return Poll::Ready(Err(Error::Invalid));
        }
    }
    if page[used..].iter().any(|byte| *byte != u8::MAX) {
        return Poll::Ready(Err(Error::Invalid));
    }
    if scan.offset() < len {
        return Poll::Pending;
    }
    let pin = proof.pin();
    if scan.verify(&pin[8..])? != word(&pin[4..]) {
        return Poll::Ready(Err(Error::Invalid));
    }
    Poll::Ready(Ok(()))
}

fn checked_image(media: &mut impl Medium, key: &VerifyingKey, proof: Proof) -> Result<(), Error> {
    proof.verify(key)?;
    check_image_bytes(media, proof)
}

fn check_image_bytes(media: &mut impl Medium, proof: Proof) -> Result<(), Error> {
    let mut scan = ImageScan::new();
    let mut page = [0; PAGE];
    loop {
        if let Poll::Ready(result) = read_image_step(&mut scan, media, proof, &mut page, None) {
            return result;
        }
    }
}

/// Boot supervisor decision after signature, image and journal verification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootTarget {
    /// Previously confirmed slot.
    Confirmed(Slot),
    /// Single trial. Arm the verified reset watchdog before handing off.
    Trial(Slot),
}

/// Watchdog transition required before releasing control to an application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WatchdogAction {
    /// Disable any inherited watchdog and verify the idle state.
    Disarm,
    /// Program and verify the trial watchdog with its reset route enabled.
    ArmTrial,
}

/// A cold-start failure which prevents handoff.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootError {
    /// Signature, image or journal verification failed.
    Update(Error),
    /// The running trial failed its board self-test before confirmation.
    SelfTest,
    /// The watchdog could not be brought to a verified safe state.
    Watchdog,
}

/// Verify a boot target and establish the watchdog state required by it.
///
/// The watchdog callback reports verified completion and is called only
/// between complete medium operations. An arm failure may leave the watchdog
/// enabled. In that case disarm it before revalidating the confirmed slot.
///
/// # Errors
/// Refuses handoff if a safe watchdog state or a verified image cannot be established.
pub fn prepare_boot(
    medium: &mut impl Medium,
    key: &VerifyingKey,
    mut watchdog: impl FnMut(WatchdogAction) -> bool,
) -> Result<BootTarget, BootError> {
    if !watchdog(WatchdogAction::Disarm) {
        return Err(BootError::Watchdog);
    }
    let target = select_boot(medium, key).map_err(BootError::Update)?;
    if matches!(target, BootTarget::Confirmed(_)) || watchdog(WatchdogAction::ArmTrial) {
        return Ok(target);
    }
    if !watchdog(WatchdogAction::Disarm) {
        return Err(BootError::Watchdog);
    }
    // The attempt was committed before arm. The same exclusive medium can now
    // select only the previously confirmed slot and settle the boot journal.
    match select_boot(medium, key).map_err(BootError::Update)? {
        target @ BootTarget::Confirmed(_) => Ok(target),
        BootTarget::Trial(_) => Err(BootError::Update(Error::Invalid)),
    }
}

/// Initialize an empty journal from a separately provisioned and verified image.
/// Call only from an authorized board manufacturing or service entry.
///
/// # Errors
/// Refuses used or dirty journals, invalid signatures, or invalid readback.
pub fn provision(
    media: &mut impl Medium,
    key: &VerifyingKey,
    slot: Slot,
    runtime: Runtime,
    envelope: &Envelope,
) -> Result<(), Error> {
    let runtime = match runtime {
        Runtime::BareMetal => SignedRuntime::BareMetal,
        Runtime::FreeRtos => SignedRuntime::FreeRtos,
    };
    let release = envelope
        .verify(&policy(slot, runtime, 0), key)
        .map_err(|_| Error::Invalid)?;
    let proof = Proof::pack(&release, envelope).ok_or(Error::Invalid)?;
    check_image_bytes(media, proof)?;
    journal(media)?.append(None, State::Stable(proof))?;
    Ok(())
}

/// Verify both the recorded fallback and any pending trial before boot.
/// Commit the attempt before returning a trial. A reset before confirmation
/// verifies and selects the fallback. A transient media error preserves the record.
///
/// # Errors
/// An invalid fallback, unsupported journal or media fault requires recovery.
pub fn select_boot(media: &mut impl Medium, key: &VerifyingKey) -> Result<BootTarget, Error> {
    let record = load(media)?;
    let confirmed = match record.state {
        State::Stable(image) => {
            checked_image(media, key, image)?;
            return Ok(BootTarget::Confirmed(image.slot()));
        }
        State::Pending { confirmed, trial } => {
            checked_image(media, key, confirmed)?;
            match checked_image(media, key, trial) {
                Ok(()) => {
                    journal(media)?.append(Some(record), State::Attempted { confirmed, trial })?;
                    return Ok(BootTarget::Trial(trial.slot()));
                }
                Err(Error::Invalid) => confirmed,
                Err(error) => return Err(error),
            }
        }
        State::Attempted { confirmed, .. } => {
            checked_image(media, key, confirmed)?;
            confirmed
        }
    };
    journal(media)?.append(Some(record), State::Stable(confirmed))?;
    Ok(BootTarget::Confirmed(confirmed.slot()))
}

/// Persist approval after the running application has passed its self-tests.
/// Supply VTOR from the live CPU. Release the reset watchdog only after success.
///
/// # Errors
/// Refuses an unattempted or unrelated image and reports failed readback or commit.
pub fn confirm_boot(media: &mut impl Medium, key: &VerifyingKey, vtor: u32) -> Result<(), Error> {
    if let Some((record, trial)) = verified_trial(media, key, vtor, true)? {
        commit_confirmation(media, record, trial)?;
    }
    Ok(())
}

/// Confirm the executing trial and then disable its watchdog. Call after local
/// self-tests and before scheduling radio or other NOR users. A normally booted
/// stable slot needs no journal write. Always verify the watchdog is off,
/// including when a previous confirmation was committed but returned an error.
///
/// # Errors
/// Refuses an unattempted or unrelated image, verification or commit failure,
/// or a failure to verify that the watchdog is disabled after committing.
pub fn finish_boot_trial(
    media: &mut impl Medium,
    key: &VerifyingKey,
    vtor: u32,
    disarm: impl FnOnce() -> bool,
) -> Result<bool, BootError> {
    finish_boot_trial_checked(media, key, vtor, || true, disarm)
}

/// Run a board self-test after verifying the trial and before committing it.
/// Confirmed slots skip the trial check so that they can offer maintenance.
/// The callbacks run between complete NOR operations, before using the radio.
///
/// # Errors
/// Reports verification, board self-test, commit or watchdog failure. A
/// rejected self-test leaves the attempt recorded and the watchdog armed.
pub fn finish_boot_trial_checked(
    media: &mut impl Medium,
    key: &VerifyingKey,
    vtor: u32,
    self_test: impl FnOnce() -> bool,
    disarm: impl FnOnce() -> bool,
) -> Result<bool, BootError> {
    let trial = verified_trial(media, key, vtor, false).map_err(BootError::Update)?;
    if let Some((record, trial)) = trial {
        if !self_test() {
            return Err(BootError::SelfTest);
        }
        commit_confirmation(media, record, trial).map_err(BootError::Update)?;
    }
    if !disarm() {
        return Err(BootError::Watchdog);
    }
    Ok(trial.is_some())
}

fn verified_trial(
    media: &mut impl Medium,
    key: &VerifyingKey,
    vtor: u32,
    check_stable: bool,
) -> Result<Option<(JournalRecord, Proof)>, Error> {
    let record = load(media)?;
    match record.state {
        State::Stable(confirmed) if confirmed.slot().xip_start() == vtor => {
            if check_stable {
                checked_image(media, key, confirmed)?;
            }
            Ok(None)
        }
        State::Pending { confirmed, .. }
            if !check_stable && confirmed.slot().xip_start() == vtor =>
        {
            Ok(None)
        }
        State::Attempted { trial, .. } if trial.slot().xip_start() == vtor => {
            checked_image(media, key, trial)?;
            Ok(Some((record, trial)))
        }
        _ => Err(Error::Invalid),
    }
}

fn commit_confirmation(
    media: &mut impl Medium,
    record: JournalRecord,
    trial: Proof,
) -> Result<(), Error> {
    journal(media)?.append(Some(record), State::Stable(trial))?;
    Ok(())
}

// Physical geometry and fixed identity offsets are required by this codec.
const _: () = {
    assert!(BODY_BYTES <= PAGE && 2 * PAGE <= SECTOR_BYTES as usize);
    assert!(IDENTITY_OFFSET >= PAGE && IDENTITY_OFFSET + IDENTITY_BYTES <= 2 * PAGE);
};
