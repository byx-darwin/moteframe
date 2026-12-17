//! Replay the two ARM generations with their build-time signatures.
use super::{
    Error, Nor, Poll, Receiver, Slot, assert_reserved_bytes, check_trial, descriptor, frame, load,
    manifest, send_signed_ab,
};
use moteframe_ota::release::{
    AdmissionError, Envelope, MANIFEST_BYTES, ReleaseManifest, Role, Runtime, Target,
};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier as _};
use std::path::Path;

const CLASS: [u8; 16] = *b"FR8029D EVB test";

struct Image {
    role: Role,
    payload: Vec<u8>,
    proof: Envelope,
    sequence: u32,
    runtime: Runtime,
    slot: Slot,
}

fn read(
    dir: &Path,
    public: &[u8],
    key: &VerifyingKey,
    runtime: Runtime,
    role: Role,
    slot: Slot,
    sequence: u32,
) -> Image {
    let name = match runtime {
        Runtime::BareMetal => "bare",
        Runtime::FreeRtos => "freertos",
    };
    let profile = match role {
        Role::Peripheral => "peripheral",
        Role::DualRole => "dual",
    };
    let side = match slot {
        Slot::A => "a",
        Slot::B => "b",
    };
    let suffix = if sequence == 1 { "-old" } else { "" };
    let stem = format!("{name}-{side}-{profile}{suffix}");
    let file = |ext| std::fs::read(dir.join(format!("{stem}.{ext}"))).unwrap();
    let payload = file("bin");
    assert!(
        payload.windows(public.len()).any(|part| part == public),
        "missing linked release key in {stem}"
    );
    let target = Target {
        class: CLASS,
        layout: 2,
        runtime,
        role,
        slot: slot as u8,
    };
    let expected = ReleaseManifest::new(target, sequence, manifest(&payload).unwrap()).unwrap();
    let body = file("manifest");
    assert_eq!(body, expected.encode(), "{stem}");
    let signature = Signature::from_der(&file("der")).unwrap();
    key.verify(&body, &signature).unwrap();
    let proof = Envelope::new(body.try_into().unwrap(), signature.to_bytes().into());
    Image {
        role,
        payload,
        proof,
        sequence: expected.sequence(),
        runtime,
        slot,
    }
}

fn rejected_before_write(old: &Image, stale: &Image, next: &Image, key: &VerifyingKey) {
    let mut nor = Nor::new(old.slot, next.slot, &old.payload);
    let before = nor.bytes.clone();
    let mutations = (nor.erases.len(), nor.writes);
    let mut bad = next.proof.encode();
    bad[MANIFEST_BYTES] ^= 1;
    let other = match old.runtime {
        Runtime::BareMetal => Runtime::FreeRtos,
        Runtime::FreeRtos => Runtime::BareMetal,
    };
    for (class, runtime, proof, error) in [
        (
            CLASS,
            old.runtime,
            &Envelope::from_bytes(bad),
            AdmissionError::Signature,
        ),
        (CLASS, old.runtime, &stale.proof, AdmissionError::Sequence),
        ([1; 16], old.runtime, &next.proof, AdmissionError::Target),
        (CLASS, other, &next.proof, AdmissionError::Target),
    ] {
        let mut rx = Receiver::new_signed_ab(&mut nor, old.slot, class, runtime, old.sequence, key);
        assert_eq!(rx.prepare(proof), Err(error));
        let begin = frame(1, &manifest(&next.payload).unwrap(), None);
        assert_eq!(
            rx.poll_receive_with_budget(&begin, |_| true),
            Poll::Ready(Err(Error::Invalid))
        );
    }
    assert_eq!((nor.erases.len(), nor.writes), mutations);
    assert_eq!(nor.bytes, before);
}

fn transition(old: &Image, next: &Image, key: &VerifyingKey, success: bool) {
    let mut nor = Nor::new(old.slot, next.slot, &old.payload);
    let before = nor.bytes.clone();
    let pin = manifest(&next.payload).unwrap();
    let mut rx = Receiver::new_signed_ab(&mut nor, old.slot, CLASS, old.runtime, old.sequence, key);
    rx.prepare(&next.proof).unwrap();
    // The running image, not the target, supplies the transport.
    let size = if old.role == Role::Peripheral {
        239
    } else {
        15
    };
    send_signed_ab(&mut rx, &next.proof, &pin, &next.payload, [size; 2]).unwrap();
    check_trial(
        &mut nor,
        next.slot,
        descriptor(old.slot, &old.payload),
        &next.payload,
        success,
    );
    // Journal generations count writes. The release floor belongs to the selected image.
    let selected = load(&mut &mut nor).unwrap().unwrap().state.confirmed();
    let active = if selected.slot() == next.slot {
        next
    } else {
        old
    };
    assert_eq!(selected, descriptor(active.slot, &active.payload));
    let mutations = (nor.erases.len(), nor.writes);
    let mut reboot = Receiver::new_signed_ab(
        &mut nor,
        active.slot,
        CLASS,
        active.runtime,
        active.sequence,
        key,
    );
    if success {
        assert_eq!(reboot.prepare(&old.proof), Err(AdmissionError::Sequence));
    } else {
        reboot.prepare(&next.proof).unwrap();
    }
    assert_eq!((nor.erases.len(), nor.writes), mutations);
    assert_reserved_bytes(&nor, next.slot, &before);
}

pub(super) fn run() {
    let dir = std::path::PathBuf::from(std::env::var_os("FR29_AB_TEST_IMAGES").unwrap());
    let public = std::fs::read(dir.join("public.sec1")).unwrap();
    assert_eq!(public.len(), 65);
    let key = VerifyingKey::from_sec1_bytes(&public).unwrap();
    for runtime in [Runtime::BareMetal, Runtime::FreeRtos] {
        for (running, target) in [(Slot::A, Slot::B), (Slot::B, Slot::A)] {
            let load =
                |role, slot, sequence| read(&dir, &public, &key, runtime, role, slot, sequence);
            for to in [Role::Peripheral, Role::DualRole] {
                let next = load(to, target, 2);
                let stale = load(to, target, 1);
                for from in [Role::Peripheral, Role::DualRole] {
                    let old = load(from, running, 1);
                    if from == to {
                        rejected_before_write(&old, &stale, &next, &key);
                    }
                    for success in [true, false] {
                        transition(&old, &next, &key, success);
                    }
                }
            }
        }
    }
}
