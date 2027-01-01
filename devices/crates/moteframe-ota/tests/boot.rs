//! Offline fixed-address loader. All media and signing material are synthetic.
#![allow(
    clippy::unwrap_used,
    reason = "deterministic test fixtures and required outcomes"
)]

use core::{ops::Range, task::Poll};
use moteframe_ota::{
    durable::{
        Backend, Command, Error, Event, Fault, Limits, Mutation, Receiver, Release, Storage,
        boot::*,
    },
    manifest,
    release::{Envelope, Policy, ReleaseManifest, Role, Runtime, Target},
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::cell::RefCell;

const S: u32 = 4096;
const APP: u32 = 4 * S;
const A: u32 = 7 * S;
const B: u32 = 10 * S;
const LOG: u32 = 15 * S;
const RAM: u32 = 0x2001_0000;
const LIMITS: Limits = Limits {
    ticks: 20_000,
    polls: 19_000,
};
const MAP: Map<'static> = Map {
    flash: 0..24 * S,
    loader: S..3 * S,
    active: APP..A,
    copies: [A..B, B..13 * S],
    receive_log: [13 * S, 14 * S],
    boot_log: [LOG, LOG + S],
    proofs: [18 * S, 19 * S],
    reserved: &[3 * S..APP, 17 * S..18 * S, 20 * S..24 * S],
    ram: 0x2000_0000..RAM,
    initial_msp: RAM,
    vector_bytes: 196,
    required: 0b1110,
};

#[path = "boot/lifecycle.rs"]
mod lifecycle;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum FaultAt {
    #[default]
    Healthy,
    DenyLog,
    DenyApp,
    Refused,
    Lost,
    FailedRead,
    UnknownRead,
    BadReadback,
    Busy,
    WrongTicket,
    Block,
    Cut {
        after: usize,
        prefix: usize,
    },
}

#[derive(Default)]
struct Medium {
    bytes: Vec<u8>,
    ops: Vec<(u32, usize)>,
    calls: usize,
    ticket: Option<u32>,
    rx: Option<u32>,
    inject: FaultAt,
}

#[derive(Default)]
struct Nor(RefCell<Medium>);
impl Nor {
    fn snapshot(&self) -> Vec<u8> {
        self.0.borrow().bytes.clone()
    }
    fn restore(&self, bytes: Vec<u8>) {
        *self.0.borrow_mut() = Medium {
            bytes,
            ..Medium::default()
        };
    }
    fn count(&self) -> usize {
        self.0.borrow().ops.len()
    }
    fn calls(&self) -> usize {
        self.0.borrow().calls
    }
    fn flip(&self, at: u32) {
        self.0.borrow_mut().bytes[at as usize] ^= 0x10;
    }
    fn fault(&self, f: FaultAt) {
        self.0.borrow_mut().inject = f;
    }
}

impl Backend for &Nor {
    fn permits(&self, r: Range<u32>) -> bool {
        let m = self.0.borrow();
        if let Some(start) = m.rx {
            return (r.start >= start && r.end <= start + 3 * S)
                || (r.start >= 13 * S && r.end <= LOG);
        }
        (m.inject != FaultAt::DenyApp && r.start >= APP && r.end <= A)
            || (m.inject != FaultAt::DenyLog && r.start >= LOG && r.end <= LOG + 2 * S)
    }

    fn read(&mut self, at: u32, out: &mut [u8]) -> Result<Poll<()>, Fault> {
        let mut m = self.0.borrow_mut();
        m.calls += 1;
        assert!(m.ticket.is_none() && out.len() <= 256);
        match m.inject {
            FaultAt::Block => return Ok(Poll::Pending),
            FaultAt::FailedRead => return Err(Fault::Refused),
            FaultAt::UnknownRead => return Err(Fault::Uncertain),
            _ => {}
        }
        out.copy_from_slice(&m.bytes[at as usize..][..out.len()]);
        if m.inject == FaultAt::BadReadback && m.ops.last().is_some_and(|(a, _)| *a == at) {
            out[0] ^= 1;
        }
        Ok(Poll::Ready(()))
    }

    fn submit(&mut self, ticket: u32, at: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault> {
        let n = match cmd {
            Mutation::Erase => S as usize,
            Mutation::Program(b) => b.len(),
        };
        assert!(self.permits(at..at + u32::try_from(n).unwrap()));
        let mut m = self.0.borrow_mut();
        m.calls += 1;
        assert!(m.ticket.is_none());
        if m.inject == FaultAt::Refused {
            return Err(Fault::Refused);
        }
        let cut = match m.inject {
            FaultAt::Cut { after, prefix } if m.ops.len() == after => Some(prefix.min(n)),
            _ => None,
        };
        let span = &mut m.bytes[at as usize..][..cut.unwrap_or(n)];
        match cmd {
            Mutation::Erase => {
                assert_eq!(at % S, 0);
                span.fill(0xff);
            }
            Mutation::Program(data) => {
                assert!(!data.is_empty() && (at % 256) as usize + data.len() <= 256);
                for (d, &s) in span.iter_mut().zip(data) {
                    assert_eq!(*d & s, s);
                    *d = s;
                }
            }
        }
        m.ops.push((at, n));
        m.ticket = Some(ticket);
        if cut.is_some() || m.inject == FaultAt::Lost {
            return Err(Fault::Uncertain);
        }
        Ok(Poll::Ready(()))
    }
    fn complete(&mut self) -> Result<Poll<u32>, Fault> {
        let mut m = self.0.borrow_mut();
        m.calls += 1;
        if m.inject == FaultAt::Busy {
            return Ok(Poll::Pending);
        }
        let t = m.ticket.take().unwrap();
        Ok(Poll::Ready(if m.inject == FaultAt::WrongTicket {
            t + 1
        } else {
            t
        }))
    }
}

struct Fixture {
    nor: Nor,
    policy: Policy,
    key: SigningKey,
    old: Vec<u8>,
    new: Vec<u8>,
    old_id: Identity,
    new_id: Identity,
}
fn payload(n: usize, b: u8) -> Vec<u8> {
    let mut v = vec![b; n];
    v[..196].fill(0);
    v[..4].copy_from_slice(&RAM.to_le_bytes());
    for off in [4, 8, 12] {
        v[off..off + 4].copy_from_slice(&(APP + 197).to_le_bytes());
    }
    v
}

fn sign(
    key: &SigningKey,
    policy: &Policy,
    slot: u8,
    version: u32,
    data: &[u8],
) -> (Identity, Envelope) {
    let target = Target {
        class: policy.class,
        layout: policy.layout,
        runtime: policy.runtime,
        role: Role::Peripheral,
        slot,
    };
    let body = ReleaseManifest::new(target, version, manifest(data).unwrap()).unwrap();
    let sig: Signature = key.sign(&body.encode());
    (
        Identity::from_manifest(&body),
        Envelope::new(body.encode(), sig.to_bytes().into()),
    )
}

const PRE: Preconditions = Preconditions {
    authenticated_loader: true,
    protected_state: true,
    exclusive_medium: true,
};
impl Fixture {
    fn new() -> Self {
        Self::images(payload(8320, 0xbb), payload(4267, 0x77))
    }
    fn images(old: Vec<u8>, new: Vec<u8>) -> Self {
        let key = SigningKey::from_slice(&[9; 32]).unwrap();
        let policy = Policy {
            class: *b"OTA test fixture",
            layout: 4,
            runtime: Runtime::FreeRtos,
            inactive_slot: 1,
            roles: [true, false],
            current_sequence: 7,
            image_length: 198..=3 * S,
        };
        let (old_id, old_proof) = sign(&key, &policy, 0, 7, &old);
        let (new_id, new_proof) = sign(&key, &policy, 1, 8, &new);
        let mut mem = vec![0x5a; MAP.flash.end as usize];
        mem[APP as usize..(17 * S) as usize].fill(0xff);
        for at in [APP, A] {
            mem[at as usize..][..old.len()].copy_from_slice(&old);
        }
        for (at, e) in MAP.proofs.into_iter().zip([old_proof, new_proof]) {
            mem[at as usize..][..136].copy_from_slice(&e.encode());
        }
        let nor = Nor::default();
        nor.restore(mem);
        Self {
            nor,
            policy,
            key,
            old,
            new,
            old_id,
            new_id,
        }
    }

    fn auth(&self) -> Trust<'_> {
        Trust {
            confirmed: self.old_id,
            approved: Some(self.new_id),
            key: self.key.verifying_key(),
            policy: &self.policy,
            prerequisites: PRE,
        }
    }
    fn drive(
        &self,
        storage: &mut Storage<&Nor>,
        trust: Trust<'_>,
        req: Request,
    ) -> Result<Outcome, Error> {
        let mut boot = Boot::open(storage, &MAP, trust, req, LIMITS, u32::MAX - 20)?;
        for i in 0..=LIMITS.polls {
            let before = self.nor.calls();
            let p = boot.poll((u32::MAX - 20).wrapping_add(i), true);
            assert!(self.nor.calls() - before <= 1);
            if let Poll::Ready(r) = p {
                let done = self.nor.calls();
                assert_eq!(
                    boot.poll(0, true),
                    Poll::Ready(Err(r.err().unwrap_or(Error::Order)))
                );
                assert_eq!(done, self.nor.calls());
                return r;
            }
        }
        panic!("poll budget exceeded");
    }
    fn with(&self, trust: Trust<'_>, req: Request) -> Result<Outcome, Error> {
        self.drive(&mut Storage::new(&self.nor), trust, req)
    }
    fn run(&self, req: Request) -> Result<Outcome, Error> {
        self.with(self.auth(), req)
    }
    fn provision(&self) -> u32 {
        let Outcome::Ready {
            generation,
            confirmed,
            ..
        } = self.run(Request::Provision).unwrap()
        else {
            panic!()
        };
        assert_eq!(confirmed, self.old_id);
        generation
    }
    fn receive(&self) {
        let slot = self.policy.inactive_slot;
        let l = MAP.receiver(slot).unwrap();
        self.nor.0.borrow_mut().rx = Some(l.candidate.start);
        let proof = Envelope::from_bytes(
            self.nor.snapshot()[MAP.proofs[usize::from(slot)] as usize..][..136]
                .try_into()
                .unwrap(),
        );
        let auth = Release::signed(&proof, &self.policy, self.key.verifying_key(), APP).unwrap();
        let mut storage = Storage::new(&self.nor);
        let mut rx = Receiver::open(
            &mut storage,
            &l,
            auth,
            self.policy.current_sequence,
            LIMITS,
            0,
        )
        .unwrap();
        let mut command = |c, expect| {
            if let Some(c) = c {
                rx.start(c, 0).unwrap();
            }
            for _ in 0..=LIMITS.polls {
                if let Poll::Ready(r) = rx.poll(1, true) {
                    assert_eq!(r, Ok(expect));
                    return;
                }
            }
            panic!();
        };
        command(None, Event::Empty);
        command(Some(Command::Begin), Event::Receiving);
        for (i, bytes) in self.new.chunks(237).enumerate() {
            command(
                Some(Command::Data(u32::try_from(i * 237).unwrap(), bytes)),
                Event::Accepted,
            );
        }
        command(Some(Command::Finish), Event::Verified);
        self.nor.0.borrow_mut().rx = None;
    }
    fn install(&self, generation: u32) -> (Trial, Entry) {
        let Outcome::Trial { trial, entry } = self.run(Request::Install(generation)).unwrap()
        else {
            panic!()
        };
        assert_eq!(trial.candidate(), self.new_id);
        (trial, entry)
    }
    fn check(&self, want: &[u8], before: &[u8]) {
        let bytes = self.nor.snapshot();
        let active = &bytes[APP as usize..A as usize];
        assert_eq!(&active[..want.len()], want);
        assert!(active[want.len()..].iter().all(|&x| x == 0xff));
        for r in [0..APP, A..LOG, LOG + 2 * S..MAP.flash.end] {
            let span = r.start as usize..r.end as usize;
            assert_eq!(bytes[span.clone()], before[span]);
        }
    }
}

#[path = "boot/injection.rs"]
mod injection;
#[path = "boot/reboot.rs"]
mod reboot;

#[path = "boot/roles.rs"]
mod roles;
