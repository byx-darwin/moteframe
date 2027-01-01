//! Drive the real receiver and installer over phase 2 RAM-only NOR. Inputs
//! are synthetic ELF load bytes. No filesystem, serial port or device API.
mod fixture;
mod nor;
use core::task::Poll;
use fixture::*;
use moteframe_ota::{
    durable::{Command, Error, Event, Receiver, Release, Storage, boot::*},
    manifest,
    release::{Envelope, ReleaseManifest, Runtime},
};
use nor::{Mode, Nor};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::io::{Read, Write};

fn proof(key: &SigningKey, body: ReleaseManifest) -> Envelope {
    let sig: Signature = key.sign(&body.encode());
    Envelope::new(body.encode(), sig.to_bytes().into())
}

fn receive(nor: &mut Nor, m: &Map<'_>, auth: Trust<'_>, e: &Envelope, raw: &[u8]) {
    nor.mode = Mode::Receive;
    let l = m.receiver(1).unwrap();
    let mut storage = Storage::new(nor);
    for resume in [false, true] {
        let release = Release::signed(e, auth.policy, auth.key, l.active.start).unwrap();
        let mut rx = Receiver::open(&mut storage, &l, release, 7, LIMITS, 0).unwrap();
        let mut step = |cmd, event| {
            if let Some(c) = cmd {
                rx.start(c, 0).unwrap();
            }
            for tick in 0..=LIMITS.polls {
                if let Poll::Ready(r) = rx.poll(tick, true) {
                    assert_eq!(r, Ok(event));
                    return;
                }
            }
            panic!();
        };
        let (mut off, last) = if resume {
            step(None, Event::ResumeAt(4096));
            step(Some(Command::Resume(4096)), Event::Receiving);
            (4096, raw.len())
        } else {
            step(None, Event::Empty);
            step(Some(Command::Begin), Event::Receiving);
            (0, 4500)
        };
        for data in raw[off..last].chunks(219) {
            step(Some(Command::Data(off as u32, data)), Event::Accepted);
            off += data.len();
        }
        if resume {
            step(Some(Command::Finish), Event::Verified);
            assert_eq!(rx.progress().durable as usize, raw.len());
        }
    }
}

fn verify(nor: &Nor, expected: &[u8], before: &[u8]) {
    let contents = nor.snapshot();
    assert_eq!(&contents[..expected.len()], expected);
    assert!(
        contents[expected.len()..SLOT as usize]
            .iter()
            .all(|&b| b == 0xff)
    );
    for span in [SLOT as usize..0x62000, 0x64000..SIZE] {
        assert_eq!(contents[span.clone()], before[span]);
    }
}

fn process(nor: &mut Nor, m: &Map<'_>, auth: Trust<'_>, r: Request) -> Outcome {
    drive(&mut Storage::new(nor), m, auth, r).unwrap()
}

fn cold_trial(nor: &mut Nor, m: &Map<'_>, auth: Trust<'_>) -> Vec<u8> {
    nor.mode = Mode::RefuseSecond;
    let req = Request::Install(1);
    {
        let mut s = Storage::new(&mut *nor);
        assert_eq!(drive(&mut s, m, auth, req), Err(Error::Media));
        assert!(s.suspect().is_none());
    }
    // Only durable bytes and fresh board authority survive this reset.
    assert_eq!(nor.erased.len(), 1);
    let snapshot = nor.snapshot();
    nor.mode = Mode::Loader;
    let event = process(nor, m, auth, req);
    assert!(
        matches!(event,Outcome::Trial{trial,entry} if trial.generation()==4 && entry.vtor==m.active.start)
    );
    assert!(nor.erased.len() >= 2 && !nor.erased[1..].contains(&nor.erased[0]));
    snapshot
}

fn quarantine(nor: &mut Nor, m: &Map<'_>, auth: Trust<'_>) {
    nor.mode = Mode::CutFirst;
    {
        let mut s = Storage::new(&mut *nor);
        assert_eq!(
            drive(&mut s, m, auth, Request::Install(1)),
            Err(Error::Uncertain)
        );
        assert!(s.suspect().is_some());
        assert_eq!(
            drive(&mut s, m, auth, Request::PowerOn),
            Err(Error::Uncertain)
        );
    }
    assert_eq!(nor.erased.len(), 1);
    let before = nor.issued();
    nor.still_isolated();
    assert_eq!(before, nor.issued());
}

fn exercise(base: u32, rt: Runtime, raw: &[u8]) {
    let m = map(base);
    let mut p = policy(rt, base);
    // Distinguish prior execution on the simulator without modifying any
    // code. Retired padding also makes the incoming image shorter.
    let mut prior = raw.to_vec();
    let label = prior.windows(11).position(|w| w == b"PASS layout").unwrap();
    prior[label..label + 11].copy_from_slice(b"PASS stable");
    prior.resize(prior.len() + 4803, 0x52);
    let old = manifest(&prior).unwrap();
    let new = manifest(raw).unwrap();
    let first = metadata(&p, 0, old);
    let second = metadata(&p, 1, new);
    // Public deterministic fixture scalar, never an operational credential.
    let key = SigningKey::from_slice(&[9; 32]).unwrap();
    let confirmed = Identity::from_manifest(&first);
    let candidate = Identity::from_manifest(&second);
    let auth = Trust {
        policy: &p,
        key: key.verifying_key(),
        confirmed,
        approved: Some(candidate),
        prerequisites: PRE,
    };
    let new_proof = proof(&key, second);
    let provision = || {
        let mut nor = Nor::fresh(base);
        nor.seed(m.copies[0].start, &prior);
        nor.seed(m.active.start, &prior);
        nor.seed(m.proofs[0], &proof(&key, first).encode());
        nor.seed(m.proofs[1], &new_proof.encode());
        assert!(matches!(
            process(&mut nor, &m, auth, Request::Provision),
            Outcome::Ready { generation: 1, .. }
        ));
        receive(&mut nor, &m, auth, &new_proof, raw);
        nor.mode = Mode::Loader;
        nor
    };
    quarantine(&mut provision(), &m, auth);
    let mut nor = provision();
    let before = nor.snapshot();
    let initial = nor.issued();
    assert!(matches!(
        process(&mut nor, &m, auth, Request::PowerOn),
        Outcome::Ready { generation: 1, .. }
    ));
    assert_eq!(nor.issued(), initial);
    let interrupted = cold_trial(&mut nor, &m, auth);
    let installed = nor.issued();
    verify(&nor, raw, &before);
    let trial = nor.snapshot();
    let Outcome::Ready {
        generation,
        confirmed: back,
        ..
    } = process(&mut nor, &m, auth, Request::PowerOn)
    else {
        panic!()
    };
    assert_eq!(back, confirmed);
    verify(&nor, &prior, &before);
    let restored = nor.issued();
    let Outcome::Trial { trial: receipt, .. } =
        process(&mut nor, &m, auth, Request::Install(generation))
    else {
        panic!()
    };
    let confirm = Request::Confirm(receipt);
    let result = process(&mut nor, &m, auth, confirm);
    assert!(matches!(result,Outcome::Advance{confirmed,..} if confirmed==candidate));
    let promoted = nor.issued();
    assert_eq!(process(&mut nor, &m, auth, confirm), result);
    assert_eq!(process(&mut nor, &m, auth, Request::PowerOn), result);
    p.current_sequence = 8;
    p.inactive_slot = 0;
    let advanced = Trust {
        policy: &p,
        key: key.verifying_key(),
        confirmed: candidate,
        approved: None,
        prerequisites: PRE,
    };
    assert!(
        matches!(process(&mut nor,&m,advanced,Request::PowerOn),Outcome::Ready{confirmed,..} if confirmed==candidate)
    );
    assert_eq!(nor.issued(), promoted);
    verify(&nor, raw, &before);

    let mut out = std::io::stdout().lock();
    for n in [initial, installed, restored, promoted] {
        out.write_all(&n.to_le_bytes()).unwrap();
    }
    out.write_all(&[0, rt as u8]).unwrap();
    out.write_all(key.verifying_key().to_sec1_point(false).as_bytes())
        .unwrap();
    out.write_all(&old).unwrap();
    out.write_all(&new).unwrap();
    for image in [before, interrupted, trial, nor.snapshot()] {
        out.write_all(&image).unwrap();
    }
}

fn main() {
    let mut packet = Vec::new();
    std::io::stdin().read_to_end(&mut packet).unwrap();
    let base = u32::from_le_bytes(packet[..4].try_into().unwrap());
    assert!(matches!(base, 0x0100_0000 | 0x0010_0000));
    let runtime = match packet[4] {
        1 => Runtime::BareMetal,
        2 => Runtime::FreeRtos,
        _ => panic!(),
    };
    exercise(base, runtime, &packet[5..]);
}
