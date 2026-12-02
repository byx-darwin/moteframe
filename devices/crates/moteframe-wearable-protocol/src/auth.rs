//! AES-128-CMAC credential derivation and proof (§14).
use crate::Status;
use aes::Aes128;
use cmac::{Cmac, KeyInit, Mac};
use core::fmt;
use zeroize::Zeroizing;
type Tagger = Cmac<Aes128>;

/// Implement with a hardware-backed root key when available. Errors fail closed.
pub trait Authenticator {
    /// Obtain a fresh 128-bit cryptographic challenge, including after power loss.
    /// # Errors
    /// Return Unavailable if a fresh challenge cannot be generated.
    fn challenge(&mut self) -> Result<[u8; 16], Status>;
    /// Consume and verify the expected installation proof in constant time.
    /// # Errors
    /// Return `AuthFailed` for mismatch, or Unavailable for backend failure.
    fn verify(
        &mut self,
        installation: &[u8; 16],
        nonce: &[u8; 16],
        proof: &[u8; 16],
    ) -> Result<(), Status>;
}
/// Derive the credential for a device and App installation on a trusted device or issuer.
#[must_use]
pub fn installation_key(root: &[u8; 16], device: &[u8; 6], installation: &[u8; 16]) -> [u8; 16] {
    let mut mac = Tagger::new(root.into());
    mac.update(&[0, 0, 0, 1]);
    mac.update(b"APP1\0");
    mac.update(device);
    mac.update(installation);
    mac.update(&[0, 0, 0, 0x80]);
    mac.finalize().into_bytes().into()
}
fn proof_mac(key: &[u8; 16], device: [u8; 6], installation: &[u8; 16], nonce: &[u8; 16]) -> Tagger {
    let mut mac = Tagger::new(key.into());
    mac.update(b"AUTH1");
    mac.update(&device);
    mac.update(installation);
    mac.update(nonce);
    mac
}
/// Compute the App's proof from its installation credential and the current device challenge.
#[must_use]
pub fn device_proof(
    key: &[u8; 16],
    device: &[u8; 6],
    installation: &[u8; 16],
    nonce: &[u8; 16],
) -> [u8; 16] {
    proof_mac(key, *device, installation, nonce)
        .finalize()
        .into_bytes()
        .into()
}
/// Software CMAC adapter, backed by a provisioned per-device secret and caller's CSPRNG.
pub struct SoftwareAuth<R> {
    device: [u8; 6],
    root: Zeroizing<[u8; 16]>,
    rng: R,
}
impl<R> fmt::Debug for SoftwareAuth<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftwareAuth").finish_non_exhaustive()
    }
}
impl<R: FnMut() -> Result<[u8; 16], Status>> SoftwareAuth<R> {
    /// Supply the manufacturer's device identity, its own root credential, and a fresh nonce source.
    pub fn new(device: [u8; 6], key: [u8; 16], rng: R) -> Self {
        Self {
            device,
            root: Zeroizing::new(key),
            rng,
        }
    }
}
impl<R: FnMut() -> Result<[u8; 16], Status>> Authenticator for SoftwareAuth<R> {
    fn challenge(&mut self) -> Result<[u8; 16], Status> {
        (self.rng)().map_err(|_| Status::Unavailable)
    }
    fn verify(
        &mut self,
        installation: &[u8; 16],
        nonce: &[u8; 16],
        proof: &[u8; 16],
    ) -> Result<(), Status> {
        let key = Zeroizing::new(installation_key(&self.root, &self.device, installation));
        proof_mac(&key, self.device, installation, nonce)
            .verify_slice(proof)
            .map_err(|_| Status::AuthFailed)
    }
}
