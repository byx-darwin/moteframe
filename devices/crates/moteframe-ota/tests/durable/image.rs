//! Candidate identity, range validation and raw payload coverage.
use super::*;

#[test]
fn reject_a_bad_map_or_identity_before_any_io() {
    let m = Port::default();
    let mut s = Storage::new(&m);
    let d = payload(8193);
    for map in [
        Layout {
            flash: RUN..LOG,
            ..MAP
        },
        Layout {
            boot_end: RUN + 4096,
            ..MAP
        },
        Layout {
            candidate: STAGE..STAGE + 8192,
            ..MAP
        },
        Layout {
            candidate: STAGE + 1..LOG,
            ..MAP
        },
        Layout {
            candidate: STAGE..LOG + 1,
            ..MAP
        },
        Layout {
            active: RUN..RUN + 4096,
            ..MAP
        },
        Layout {
            journals: [LOG, LOG],
            ..MAP
        },
        Layout {
            journals: [LOG, LOG + 1],
            ..MAP
        },
        Layout {
            journals: [LOG, RUN],
            ..MAP
        },
        Layout {
            journals: [STAGE, LOG],
            ..MAP
        },
        Layout {
            journals: [LOG, 0xffff_f000],
            ..MAP
        },
        Layout {
            ram: RUN..STAGE,
            ..MAP
        },
        Layout {
            vector_bytes: 5,
            ..MAP
        },
        Layout {
            vector_bytes: 260,
            ..MAP
        },
    ] {
        assert!(matches!(
            Receiver::open(&mut s, &map, pin(&d), 7, LIMITS, 0),
            Err(Error::Layout)
        ));
    }
    for (origin, id, seq) in [(STAGE, [3; 32], 8), (RUN, [0; 32], 8), (RUN, [7; 32], 7)] {
        let release = Release::pinned(id, seq, origin, manifest(&d).unwrap());
        assert!(matches!(
            Receiver::open(&mut s, &MAP, release, 7, LIMITS, 0),
            Err(Error::Identity)
        ));
    }
    for n in [0, 197, 131_073, u32::MAX] {
        let mut raw = manifest(&d).unwrap();
        raw[..4].copy_from_slice(&n.to_le_bytes());
        let release = Release::pinned([9; 32], 8, RUN, raw);
        assert!(matches!(
            Receiver::open(&mut s, &MAP, release, 7, LIMITS, 0),
            Err(Error::Layout)
        ));
    }
    for limits in [
        Limits { ticks: 0, ..LIMITS },
        Limits {
            ticks: 0x8000_0000,
            ..LIMITS
        },
        Limits { polls: 0, ..LIMITS },
    ] {
        assert!(matches!(
            Receiver::open(&mut s, &MAP, pin(&d), 7, limits, 0),
            Err(Error::Layout)
        ));
    }
    assert_eq!(m.borrow().calls, 0);
}

#[test]
fn reject_misaligned_stack_bad_thumb_and_staging_vectors_before_erase() {
    for (offset, value) in [
        (0, MAP.ram.start),
        (0, MAP.ram.end - 4),
        (0, MAP.ram.end + 8),
        (4, RUN + 1),
        (4, 0),
        (4, RUN + 196),
        (4, STAGE + 197),
        (4, RUN + 513),
        (192, STAGE + 201),
    ] {
        let mut d = payload(512);
        d[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let m = Port::default();
        let mut s = Storage::new(&m);
        let mut rx = open(&mut s, &d);
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        assert_eq!(
            send(&mut rx, Command::Data(0, &d[..256])),
            Err(Error::Vectors)
        );
        assert_eq!(m.borrow().writes.len(), 0);
    }
}

#[test]
fn finish_hashes_exact_bytes_checks_crc_and_inspects_every_erased_tail_byte() {
    let d = payload(4315);
    for corrupt in [4, 200, 4095, 4314, 4315, 4352, 8191, 8192, 8193] {
        let mut raw = manifest(&d).unwrap();
        if corrupt == 8192 {
            raw[4] ^= 1;
        }
        if corrupt == 8193 {
            raw[8] ^= 1;
        }
        let m = Port::default();
        let mut s = Storage::new(&m);
        let mut rx = Receiver::open(
            &mut s,
            &MAP,
            Release::pinned([1; 32], 12, RUN, raw),
            0,
            LIMITS,
            0,
        )
        .unwrap();
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &d, 0, 244);
        if corrupt < 8192 {
            m.borrow_mut().bytes[corrupt] ^= 1;
        }
        let before = m.borrow().writes.len();
        let error = if corrupt == 4 {
            Error::Vectors
        } else {
            Error::Verify
        };
        assert_eq!(send(&mut rx, Command::Finish), Err(error));
        assert_eq!(rx.progress().durable, 4096);
        assert_eq!(m.borrow().writes.len(), before);
    }
}

#[test]
fn whole_sector_short_final_page_and_maximum_candidate_reopen_without_writes() {
    for len in [198, 256, 4095, 4096, 4097, 131_072] {
        let mut d = payload(len);
        d[192..196].copy_from_slice(&(RUN + 197).to_le_bytes());
        let m = Port::default();
        let mut s = Storage::new(&m);
        {
            let mut rx = open(&mut s, &d);
            assert_eq!(drive(&mut rx), Ok(Event::Empty));
            assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
            feed(&mut rx, &d, 0, 256);
            assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
        }
        let done = m.borrow().writes.len();
        assert_eq!(drive(&mut open(&mut s, &d)), Ok(Event::Verified));
        m.borrow_mut().bytes[len - 1] ^= 1;
        assert_eq!(drive(&mut open(&mut s, &d)), Err(Error::Verify));
        assert_eq!(m.borrow().writes.len(), done);
    }
}

#[cfg(feature = "release-auth")]
#[test]
fn fresh_signed_admission_on_reconnect_does_not_trust_an_old_sequence() {
    use moteframe_ota::release::{
        AdmissionError, Envelope, Policy, ReleaseManifest, Role, Runtime, Target,
    };
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    let key = SigningKey::from_slice(&[9; 32]).unwrap();
    let verify = key.verifying_key();
    let policy = Policy {
        class: *b"OTA test fixture",
        layout: 4,
        runtime: Runtime::FreeRtos,
        inactive_slot: 1,
        roles: [true, false],
        current_sequence: 7,
        image_length: 198..=131_072,
    };
    let target = Target {
        class: policy.class,
        layout: policy.layout,
        runtime: policy.runtime,
        role: Role::Peripheral,
        slot: 1,
    };
    let d = payload(4500);
    let body = ReleaseManifest::new(target, 8, manifest(&d).unwrap())
        .unwrap()
        .encode();
    let signature: Signature = key.sign(&body);
    let proof = Envelope::new(body, signature.to_bytes().into());
    let mut damaged = proof.encode();
    damaged[80] ^= 1;
    assert!(matches!(
        Release::signed(&Envelope::from_bytes(damaged), &policy, verify, RUN),
        Err(AdmissionError::Signature)
    ));
    let m = Port::default();
    let mut s = Storage::new(&m);
    {
        let auth = Release::signed(&proof, &policy, verify, RUN).unwrap();
        let mut rx = Receiver::open(&mut s, &MAP, auth, 7, LIMITS, 0).unwrap();
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &d[..4096], 0, 15);
    }
    let old = m.borrow().writes.len();
    let stale = Policy {
        current_sequence: 8,
        ..policy.clone()
    };
    assert!(matches!(
        Release::signed(&proof, &stale, verify, RUN),
        Err(AdmissionError::Sequence)
    ));
    let auth = Release::signed(&proof, &policy, verify, RUN).unwrap();
    let mut rx = Receiver::open(&mut s, &MAP, auth, 7, LIMITS, 0).unwrap();
    assert_eq!(drive(&mut rx), Ok(Event::ResumeAt(4096)));
    assert_eq!(m.borrow().writes.len(), old);
}
