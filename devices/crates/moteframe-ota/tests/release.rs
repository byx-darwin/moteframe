//! Signed update admission against a NOR model with mutation counting.
#![cfg(feature = "release-auth")]
#![allow(
    clippy::unwrap_used,
    reason = "the test fixture and signed admissions must succeed"
)]

use core::task::Poll;
use moteframe_ota::{
    Error, Geometry, Install, Medium, Receiver,
    release::{
        AdmissionError, Envelope, Policy, ReleaseManifest, ReleaseReceiver, Role, Runtime, Target,
    },
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::cell::Cell;

const CLASS: [u8; 16] = *b"OTA release test";
const TARGET: Target = Target {
    class: CLASS,
    layout: 2,
    runtime: Runtime::BareMetal,
    role: Role::DualRole,
    slot: 1,
};
const POLICY: Policy = Policy {
    class: CLASS,
    layout: 2,
    runtime: Runtime::BareMetal,
    inactive_slot: 1,
    roles: [true, true],
    current_sequence: 7,
    image_length: 8..=32,
};
const PAYLOAD: [u8; 8] = [20, 31, 42, 53, 64, 75, 86, 97];

struct Nor<'a> {
    bytes: &'a Cell<[u8; 32]>,
    mutations: &'a Cell<u32>,
}
impl Medium for Nor<'_> {
    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), Error> {
        output.copy_from_slice(&self.bytes.get()[offset as usize..][..output.len()]);
        Ok(())
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        let mut bytes = self.bytes.get();
        bytes[offset as usize..][..4].fill(0xff);
        self.bytes.set(bytes);
        self.mutations.set(self.mutations.get() + 1);
        Ok(())
    }
    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), Error> {
        let mut bytes = self.bytes.get();
        let page = &mut bytes[offset as usize..][..data.len()];
        for (written, value) in page.iter_mut().zip(data) {
            assert_eq!(*written & value, *value);
            *written &= value;
        }
        self.bytes.set(bytes);
        self.mutations.set(self.mutations.get() + 1);
        Ok(())
    }
}

struct Installer;
impl Geometry for Installer {
    const ERASE_BYTES: u32 = 4;
    const CHECKPOINT_BYTES: u32 = 4;
    const ERASE_US: u32 = 1;
    const PROGRAM_US: u32 = 1;
}
impl Install<Nor<'_>, 4> for Installer {
    type Geometry = Self;
    fn poll_begin(
        &mut self,
        _: &mut Nor<'_>,
        _: &[u8; 40],
        _: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        Poll::Ready(Ok(0))
    }
    fn poll_finish(
        &mut self,
        _: &mut Nor<'_>,
        _: &[u8; 40],
        _: Option<(u32, &mut [u8; 4])>,
        _: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        Poll::Ready(Ok(()))
    }
}

fn key(byte: u8) -> SigningKey {
    SigningKey::from_slice(&[byte; 32]).unwrap()
}

fn signed(key: &SigningKey, target: Target, sequence: u32, payload: &[u8]) -> Envelope {
    let manifest =
        ReleaseManifest::new(target, sequence, moteframe_ota::manifest(payload).unwrap())
            .unwrap()
            .encode();
    let signature: Signature = key.sign(&manifest);
    Envelope::new(manifest, signature.to_bytes().into())
}

fn send(rx: &mut ReleaseReceiver<'_, Nor<'_>, Installer, 4>, frame: &[u8]) -> Result<(), Error> {
    match rx.poll_receive_with_budget(frame, |_| true) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("the test storage does not yield"),
    }
}

fn open(operation: u8, offset: Option<u32>) -> Vec<u8> {
    let mut frame = vec![operation];
    frame.extend_from_slice(&moteframe_ota::manifest(&PAYLOAD).unwrap()[..8]);
    if let Some(offset) = offset {
        frame.extend(offset.to_le_bytes());
    }
    frame
}

#[test]
fn rejects_unsigned_stale_foreign_and_out_of_range_releases_before_any_mutation() {
    let bytes = Cell::new([0xa5; 32]);
    let mutations = Cell::new(0);
    let medium = Nor {
        bytes: &bytes,
        mutations: &mutations,
    };
    let signer = key(3);
    let mut rx = ReleaseReceiver::new(
        Receiver::with_policy(medium, Installer, [0; 40]),
        POLICY,
        signer.verifying_key(),
    );

    assert_eq!(send(&mut rx, &open(1, None)), Err(Error::Invalid));
    assert_eq!(
        send(&mut rx, &[2, 0, 0, 0, 0, 1, 2, 3, 4]),
        Err(Error::Invalid)
    );
    assert_eq!(send(&mut rx, &[3]), Err(Error::Invalid));

    let wrong_key = key(4);
    let invalid = [
        (
            signed(&wrong_key, TARGET, 8, &PAYLOAD),
            AdmissionError::Signature,
        ),
        (
            signed(
                &signer,
                Target {
                    class: [3; 16],
                    ..TARGET
                },
                8,
                &PAYLOAD,
            ),
            AdmissionError::Target,
        ),
        (
            signed(
                &signer,
                Target {
                    layout: 1,
                    ..TARGET
                },
                8,
                &PAYLOAD,
            ),
            AdmissionError::Target,
        ),
        (
            signed(&signer, Target { slot: 0, ..TARGET }, 8, &PAYLOAD),
            AdmissionError::Target,
        ),
        (
            signed(
                &signer,
                Target {
                    runtime: Runtime::FreeRtos,
                    ..TARGET
                },
                8,
                &PAYLOAD,
            ),
            AdmissionError::Target,
        ),
        (
            signed(&signer, TARGET, 7, &PAYLOAD),
            AdmissionError::Sequence,
        ),
        (
            signed(&signer, TARGET, 8, &[0; 33]),
            AdmissionError::ImageLength,
        ),
    ];
    for (proof, error) in invalid {
        assert_eq!(rx.admit(&proof), Err(error));
        assert_eq!(send(&mut rx, &open(1, None)), Err(Error::Invalid));
        assert_eq!(mutations.get(), 0);
        assert_eq!(bytes.get(), [0xa5; 32]);
    }
}

#[test]
fn reconnect_requires_the_same_signed_release_and_retains_the_verified_checkpoint() {
    let bytes = Cell::new([0xa5; 32]);
    let mutations = Cell::new(0);
    let medium = Nor {
        bytes: &bytes,
        mutations: &mutations,
    };
    let signer = key(3);
    let mut rx = ReleaseReceiver::new(
        Receiver::with_policy(medium, Installer, [0; 40]),
        POLICY,
        signer.verifying_key(),
    );
    let proof = signed(&signer, TARGET, 8, &PAYLOAD);
    rx.admit(&proof).unwrap();
    assert_eq!(mutations.get(), 0);
    send(&mut rx, &open(1, None)).unwrap();
    send(&mut rx, &[&[2, 0, 0, 0, 0][..], &PAYLOAD[..4]].concat()).unwrap();
    rx.suspend();

    let different = signed(
        &signer,
        Target {
            role: Role::Peripheral,
            ..TARGET
        },
        9,
        &PAYLOAD,
    );
    assert_eq!(rx.admit(&different), Err(AdmissionError::TransferBound));
    assert_eq!(send(&mut rx, &open(4, Some(4))), Err(Error::Invalid));
    assert_eq!(mutations.get(), 2);
    rx.admit(&proof).unwrap();
    send(&mut rx, &open(4, Some(4))).unwrap();
    send(&mut rx, &[&[2, 4, 0, 0, 0][..], &PAYLOAD[4..]].concat()).unwrap();
    send(&mut rx, &[3]).unwrap();
    assert_eq!(&bytes.get()[..8], &PAYLOAD);
    assert_eq!(mutations.get(), 4);
}

#[test]
fn valid_length_and_crc_do_not_authorize_an_unverified_digest_or_role() {
    let signer = key(3);
    let proof = signed(&signer, TARGET, 8, &PAYLOAD);
    let mut bad = proof.encode();
    bad[32 + 8] ^= 1;
    let tampered = Envelope::from_bytes(bad);
    assert!(matches!(
        tampered.verify(&POLICY, signer.verifying_key()),
        Err(AdmissionError::Signature)
    ));
    let policy = Policy {
        roles: [true, false],
        ..POLICY
    };
    assert!(matches!(
        proof.verify(&policy, signer.verifying_key()),
        Err(AdmissionError::Target)
    ));
}

#[test]
fn verifies_offline_and_only_opens_the_next_link_after_exact_proof_replay() {
    use moteframe_ota::release::Fragments;

    let bytes = Cell::new([0xa5; 32]);
    let mutations = Cell::new(0);
    let medium = Nor {
        bytes: &bytes,
        mutations: &mutations,
    };
    let signer = key(3);
    let mut rx = ReleaseReceiver::new(
        Receiver::with_policy(medium, Installer, [0; 40]),
        POLICY,
        signer.verifying_key(),
    );
    let proof = signed(&signer, TARGET, 8, &PAYLOAD);
    let bytes = proof.encode();
    let mut fragments = Fragments::new();
    assert!(fragments.push(0, &bytes[..18]).unwrap().is_none());
    assert!(matches!(
        fragments.push(19, &bytes[19..37]),
        Err(AdmissionError::Format)
    ));
    assert!(matches!(
        fragments.push(18, &bytes[18..36]),
        Err(AdmissionError::Format)
    ));
    assert!(matches!(
        fragments.push(0, &bytes[..19]),
        Err(AdmissionError::Format)
    ));
    let mut complete = None;
    for (index, chunk) in bytes.chunks(18).enumerate() {
        complete = fragments
            .push(u8::try_from(18 * index).unwrap(), chunk)
            .unwrap();
        assert_eq!(complete.is_some(), index == 7);
    }
    let received = complete.unwrap();
    rx.prepare(&received).unwrap();
    let begin = open(1, None);
    assert_eq!(send(&mut rx, &begin), Err(Error::Invalid));
    let other = signed(&signer, TARGET, 9, &PAYLOAD);
    assert_eq!(
        rx.admit_prepared(&other),
        Err(AdmissionError::ProofRequired)
    );
    assert_eq!(send(&mut rx, &begin), Err(Error::Invalid));
    assert_eq!(mutations.get(), 0);
    rx.admit_prepared(&proof).unwrap();
    send(&mut rx, &begin).unwrap();
    rx.suspend();
    assert_eq!(send(&mut rx, &open(4, Some(0))), Err(Error::Invalid));
    rx.admit_prepared(&proof).unwrap();
    send(&mut rx, &open(4, Some(0))).unwrap();
}
