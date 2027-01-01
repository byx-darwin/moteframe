//! Signed, independently published firmware admission.
//!
//! The receiver requires a verified envelope on each connection. The board
//! retains control of the verification deadline, transport trust and boot journal.

use core::{fmt, ops::RangeInclusive, task::Poll};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use sha2::{Digest, Sha256};

use crate::{Error, Install, MaintenanceStatus, Medium, Receiver, word};

/// Number of bytes signed by the release key.
pub const MANIFEST_BYTES: usize = 72;
/// Number of bytes in the P-256 envelope using fixed-width r and s.
pub const ENVELOPE_BYTES: usize = MANIFEST_BYTES + 64;
const MAGIC: [u8; 4] = *b"MFU1";

/// Runtime of the target image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Runtime {
    /// Foreground bare-metal executor.
    BareMetal = 1,
    /// `FreeRTOS` executor.
    FreeRtos = 2,
}

/// Role profile packaged in the target image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Role {
    /// Peripheral with OTA service.
    Peripheral = 1,
    /// Central and Peripheral with the same OTA service.
    DualRole = 2,
}

/// Identities bound to the exact target image.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Target {
    /// Board compatibility class, including revisions requiring different images.
    pub class: [u8; 16],
    /// Version of the boot and partition layout.
    pub layout: u16,
    /// Runtime of the image.
    pub runtime: Runtime,
    /// Role profile of the image.
    pub role: Role,
    /// Board-defined logical slot ID, independent of its physical address.
    pub slot: u8,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("layout", &self.layout)
            .field("runtime", &self.runtime)
            .field("role", &self.role)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

/// The verified boot state and limits supplied by the board.
#[derive(Clone)]
pub struct Policy {
    /// The class provisioned on this board.
    pub class: [u8; 16],
    /// This firmware's boot and partition layout.
    pub layout: u16,
    /// The running runtime. A role change leaves this unchanged.
    pub runtime: Runtime,
    /// The unused slot in the current confirmed layout.
    pub inactive_slot: u8,
    /// Support for `Peripheral` and `DualRole`, in that order.
    pub roles: [bool; 2],
    /// The trusted release sequence floor. Only a larger sequence is admitted.
    pub current_sequence: u32,
    /// The payload range allowed by this board and slot.
    pub image_length: RangeInclusive<u32>,
}

impl fmt::Debug for Policy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Policy")
            .field("layout", &self.layout)
            .field("runtime", &self.runtime)
            .field("inactive_slot", &self.inactive_slot)
            .field("roles", &self.roles)
            .field("current_sequence", &self.current_sequence)
            .field("image_length", &self.image_length)
            .finish_non_exhaustive()
    }
}

/// Why a release could not be admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmissionError {
    /// The envelope or fragment has invalid encoding.
    Format,
    /// Hardware, layout, runtime, role or target slot is incompatible.
    Target,
    /// Sequence fails the trusted minimum or would wrap.
    Sequence,
    /// Payload length does not fit this target.
    ImageLength,
    /// The signature does not verify against the provisioned key.
    Signature,
    /// The connection did not replay the prepared envelope.
    ProofRequired,
    /// The receiver still owns work or a published trial for another release.
    TransferBound,
}

/// Canonical metadata that is signed before publishing an OTA artifact.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ReleaseManifest {
    target: Target,
    sequence: u32,
    image: [u8; 40],
}

impl fmt::Debug for ReleaseManifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReleaseManifest")
            .field("target", &self.target)
            .field("sequence", &self.sequence)
            .field("length", &word(&self.image))
            .finish_non_exhaustive()
    }
}

impl ReleaseManifest {
    /// Construct signable metadata. The image field is the existing
    /// little-endian length and CRC-32 followed by its SHA-256 digest.
    ///
    /// # Errors
    /// Rejects invalid identity, a reserved sequence, or an empty payload.
    pub fn new(target: Target, sequence: u32, image: [u8; 40]) -> Result<Self, AdmissionError> {
        if target.class == [0; 16] || target.class == [0xff; 16] || target.layout == 0 {
            return Err(AdmissionError::Format);
        }
        if sequence == 0 {
            return Err(AdmissionError::Sequence);
        }
        if word(&image) == 0 {
            return Err(AdmissionError::ImageLength);
        }
        Ok(Self {
            target,
            sequence,
            image,
        })
    }

    /// Encode the canonical body for ECDSA with SHA-256.
    #[must_use]
    pub fn encode(&self) -> [u8; MANIFEST_BYTES] {
        let mut bytes = [0; MANIFEST_BYTES];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..20].copy_from_slice(&self.target.class);
        bytes[20..22].copy_from_slice(&self.target.layout.to_le_bytes());
        bytes[22] = self.target.runtime as u8;
        bytes[23] = self.target.role as u8;
        bytes[24] = self.target.slot;
        bytes[28..32].copy_from_slice(&self.sequence.to_le_bytes());
        bytes[32..].copy_from_slice(&self.image);
        bytes
    }

    fn decode(bytes: &[u8; MANIFEST_BYTES]) -> Result<Self, AdmissionError> {
        if bytes[..4] != MAGIC || bytes[25..28] != [0; 3] {
            return Err(AdmissionError::Format);
        }
        let runtime = match bytes[22] {
            1 => Runtime::BareMetal,
            2 => Runtime::FreeRtos,
            _ => return Err(AdmissionError::Format),
        };
        let role = match bytes[23] {
            1 => Role::Peripheral,
            2 => Role::DualRole,
            _ => return Err(AdmissionError::Format),
        };
        let mut class = [0; 16];
        class.copy_from_slice(&bytes[4..20]);
        let mut image = [0; 40];
        image.copy_from_slice(&bytes[32..]);
        Self::new(
            Target {
                class,
                layout: u16::from_le_bytes([bytes[20], bytes[21]]),
                runtime,
                role,
                slot: bytes[24],
            },
            word(&bytes[28..]),
            image,
        )
    }

    fn check(&self, policy: &Policy, incumbent: Option<u8>) -> Result<(), AdmissionError> {
        let target = self.target;
        if target.class != policy.class
            || target.layout != policy.layout
            || target.runtime != policy.runtime
            || target.slot != incumbent.unwrap_or(policy.inactive_slot)
            || !policy.roles[usize::from(target.role as u8 - 1)]
        {
            return Err(AdmissionError::Target);
        }
        if match incumbent {
            None => self.sequence <= policy.current_sequence,
            Some(_) => self.sequence != policy.current_sequence,
        } {
            return Err(AdmissionError::Sequence);
        }
        if !policy.image_length.contains(&word(&self.image)) {
            return Err(AdmissionError::ImageLength);
        }
        Ok(())
    }

    /// Authenticated target after verification, or the signer's intent before encoding.
    #[must_use]
    pub const fn target(&self) -> Target {
        self.target
    }

    /// Signed release sequence.
    #[must_use]
    pub const fn sequence(&self) -> u32 {
        self.sequence
    }
}

/// Fixed-format signature and metadata. The byte buffer is never printed by Debug.
pub struct Envelope([u8; ENVELOPE_BYTES]);

impl fmt::Debug for Envelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Envelope").finish_non_exhaustive()
    }
}

impl Envelope {
    /// Package the canonical manifest and the fixed-width big-endian r and s.
    #[must_use]
    pub fn new(manifest: [u8; MANIFEST_BYTES], signature: [u8; 64]) -> Self {
        let mut bytes = [0; ENVELOPE_BYTES];
        bytes[..MANIFEST_BYTES].copy_from_slice(&manifest);
        bytes[MANIFEST_BYTES..].copy_from_slice(&signature);
        Self(bytes)
    }

    /// Wrap incoming bytes. Call verify before acting on any fields.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; ENVELOPE_BYTES]) -> Self {
        Self(bytes)
    }

    /// Return bytes to distribute alongside the image.
    #[must_use]
    pub const fn encode(&self) -> [u8; ENVELOPE_BYTES] {
        self.0
    }

    /// Check canonical format, board constraints and the signature for this release.
    ///
    /// # Errors
    /// Returns the first failed check, without exposing any key or payload bytes.
    pub fn verify(
        &self,
        policy: &Policy,
        key: &VerifyingKey,
    ) -> Result<ReleaseManifest, AdmissionError> {
        self.verify_bound(policy, key, None)
    }

    // Only the boot verifier may request equality with the trusted floor.
    // Its caller also pins the exact signed body of that confirmed release.
    pub(crate) fn verify_bound(
        &self,
        policy: &Policy,
        key: &VerifyingKey,
        incumbent: Option<u8>,
    ) -> Result<ReleaseManifest, AdmissionError> {
        let (body, signature) = self
            .0
            .split_first_chunk::<MANIFEST_BYTES>()
            .ok_or(AdmissionError::Format)?;
        let release = ReleaseManifest::decode(body)?;
        release.check(policy, incumbent)?;
        let signature = Signature::from_slice(signature).map_err(|_| AdmissionError::Signature)?;
        key.verify(body, &signature)
            .map_err(|_| AdmissionError::Signature)?;
        Ok(release)
    }
}

/// Bounded assembly for a 20-byte GATT write value.
///
/// A fragment is an unsigned one-byte byte offset followed by up to 18 bytes
/// after the application opcode. Only consecutive fragments are accepted.
pub struct Fragments {
    written: u8,
    bytes: [u8; ENVELOPE_BYTES],
}

impl fmt::Debug for Fragments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fragments")
            .field("received", &self.written)
            .finish_non_exhaustive()
    }
}

impl Default for Fragments {
    fn default() -> Self {
        Self::new()
    }
}

impl Fragments {
    /// Start without a partial envelope.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            written: 0,
            bytes: [0; ENVELOPE_BYTES],
        }
    }

    /// Discard this connection's incomplete proof.
    pub const fn reset(&mut self) {
        self.written = 0;
    }

    /// Append one fragment and return the envelope only after all bytes arrive.
    ///
    /// # Errors
    /// Rejects out-of-order, empty and oversized fragments and discards staged bytes.
    pub fn push(
        &mut self,
        offset: u8,
        fragment: &[u8],
    ) -> Result<Option<Envelope>, AdmissionError> {
        if offset != self.written || !(1..=18).contains(&fragment.len()) {
            self.reset();
            return Err(AdmissionError::Format);
        }
        let start = usize::from(offset);
        let end = start + fragment.len();
        let Some(target) = self.bytes.get_mut(start..end) else {
            self.reset();
            return Err(AdmissionError::Format);
        };
        target.copy_from_slice(fragment);
        self.written = u8::try_from(end).map_err(|_| AdmissionError::Format)?;
        if end == ENVELOPE_BYTES {
            self.reset();
            return Ok(Some(Envelope::from_bytes(self.bytes)));
        }
        Ok(None)
    }
}

/// Signed admission in front of the existing resumable receiver.
///
/// The caller must suspend this adapter at every transport disconnect. A suspended
/// transfer retains its signed release, but its next connection must prove it anew.
pub struct ReleaseReceiver<'key, M, I, const PAGE: usize, const RETRY: usize = 15> {
    inner: Receiver<M, I, PAGE, RETRY>,
    policy: Policy,
    key: &'key VerifyingKey,
    release: Option<ReleaseManifest>,
    prepared: Option<[u8; 32]>,
    admitted: bool,
}

impl<M, I, const PAGE: usize, const RETRY: usize> fmt::Debug
    for ReleaseReceiver<'_, M, I, PAGE, RETRY>
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReleaseReceiver")
            .field("admitted", &self.admitted)
            .finish_non_exhaustive()
    }
}

impl<'key, M: Medium, I: Install<M, PAGE>, const PAGE: usize, const RETRY: usize>
    ReleaseReceiver<'key, M, I, PAGE, RETRY>
{
    /// Start blocked, with the board's policy and provisioned public key.
    #[must_use]
    pub const fn new(
        inner: Receiver<M, I, PAGE, RETRY>,
        policy: Policy,
        key: &'key VerifyingKey,
    ) -> Self {
        Self {
            inner,
            policy,
            key,
            release: None,
            prepared: None,
            admitted: false,
        }
    }

    /// Approve a signed envelope during a board-authorized verification window.
    ///
    /// # Errors
    /// Rejects an invalid proof or a change of release during an owned transfer.
    /// A rejection closes admission until the peer presents an accepted proof.
    pub fn admit(&mut self, proof: &Envelope) -> Result<(), AdmissionError> {
        self.prepare(proof)?;
        self.admitted = true;
        Ok(())
    }

    /// Verify and retain the proof while no link requires radio service.
    ///
    /// This method keeps the write gate closed. A subsequent connection must
    /// replay the exact verified envelope with [`Self::admit_prepared`].
    ///
    /// # Errors
    /// Rejects invalid, out-of-policy and conflicting releases.
    pub fn prepare(&mut self, proof: &Envelope) -> Result<(), AdmissionError> {
        self.admitted = false;
        let release = proof.verify(&self.policy, self.key)?;
        if self.release != Some(release) {
            if self.inner.maintenance_status() != MaintenanceStatus::Idle {
                return Err(AdmissionError::TransferBound);
            }
            self.inner.abort();
            self.inner.install.bind_release(release, proof);
            self.inner.trusted = release.image;
            self.release = Some(release);
        }
        self.prepared = Some(Sha256::digest(proof.0.as_slice()).into());
        Ok(())
    }

    /// Open the write gate for an exact replay of the already verified proof.
    ///
    /// This hashes the envelope and skips public-key arithmetic. A mismatch
    /// closes the current gate and retains the original verified package.
    ///
    /// # Errors
    /// Returns [`AdmissionError::ProofRequired`] for any other proof.
    pub fn admit_prepared(&mut self, proof: &Envelope) -> Result<(), AdmissionError> {
        self.admitted = self.prepared == Some(Sha256::digest(proof.0.as_slice()).into());
        if self.admitted {
            Ok(())
        } else {
            Err(AdmissionError::ProofRequired)
        }
    }

    /// Close admission and suspend the checkpoint until the next authorized peer.
    pub fn suspend(&mut self) {
        self.admitted = false;
        self.inner.suspend();
    }

    /// Discard a suspended, unpublished transfer on explicit local cancellation.
    pub fn abort_suspended(&mut self) -> bool {
        if self.maintenance_status() != MaintenanceStatus::Suspended {
            return false;
        }
        self.discard_admission();
        true
    }

    /// Whether this receiver retains a verified proof for replay.
    #[must_use]
    pub const fn has_prepared_release(&self) -> bool {
        self.prepared.is_some()
    }

    /// Revoke an idle prepared release on local cancellation after disconnect.
    /// Refuses while a connection is admitted or the receiver owns other work.
    pub fn abort_prepared(&mut self) -> bool {
        if self.admitted
            || !self.has_prepared_release()
            || self.maintenance_status() != MaintenanceStatus::Idle
        {
            return false;
        }
        self.discard_admission();
        true
    }

    fn discard_admission(&mut self) {
        self.inner.abort();
        self.release = None;
        self.prepared = None;
        self.admitted = false;
    }

    /// Report OTA work held by the receiver.
    #[must_use]
    pub fn maintenance_status(&self) -> MaintenanceStatus {
        self.inner.maintenance_status()
    }

    /// Advance a write only on a connection with an authenticated release.
    pub fn poll_receive_with_budget(
        &mut self,
        frame: &[u8],
        permit_work: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        if !self.admitted {
            return Poll::Ready(Err(Error::Invalid));
        }
        self.inner.poll_receive_with_budget(frame, permit_work)
    }
}
