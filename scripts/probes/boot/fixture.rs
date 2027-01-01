//! Synthetic launch contract shared by the two independent consumers.
//! The public loader has no default map, key, privilege or version policy.
use core::task::Poll;
use moteframe_ota::{
    durable::{Backend, Error, Limits, Storage, boot::*},
    release::{Policy, ReleaseManifest, Role, Runtime, Target},
};

pub const SLOT: u32 = 128 * 1024;
pub const APP: u32 = 65536;
pub const END: u32 = 0x76000;
pub const SIZE: usize = (END - APP) as usize;
pub const LIMITS: Limits = Limits {
    polls: 30_000,
    ticks: 40_000,
};

pub fn map(base: u32) -> Map<'static> {
    Map {
        flash: base..base + 0x80000,
        loader: base + 4096..base + APP,
        active: base + APP..base + APP + SLOT,
        // Deliberately reverse the two physical copies and keep logs
        // disjoint from the two phase 3 receive sectors.
        copies: [
            base + 0x50000..base + 0x70000,
            base + 0x30000..base + 0x50000,
        ],
        receive_log: [base + 0x70000, base + 0x71000],
        boot_log: [base + 0x72000, base + 0x73000],
        proofs: [base + 0x74000, base + 0x75000],
        reserved: &[],
        ram: 0x2000_0000..0x2001_0000,
        initial_msp: 0x2001_0000,
        vector_bytes: 196,
        required: 0b1110 | (1 << 11) | (1 << 14) | (1 << 15) | (1 << 22) | (1 << 31) | (1 << 45),
    }
}

pub fn policy(rt: Runtime, base: u32) -> Policy {
    Policy {
        class: *b"loader synthetic",
        layout: if base == 0x0010_0000 { 5 } else { 4 },
        runtime: rt,
        inactive_slot: 1,
        roles: [true, false],
        current_sequence: 7,
        image_length: 198..=SLOT,
    }
}

pub fn metadata(p: &Policy, slot: u8, image: [u8; 40]) -> ReleaseManifest {
    let t = Target {
        class: p.class,
        layout: p.layout,
        runtime: p.runtime,
        role: Role::Peripheral,
        slot,
    };
    ReleaseManifest::new(t, 7 + u32::from(slot), image).unwrap()
}

pub const PRE: Preconditions = Preconditions {
    authenticated_loader: true,
    protected_state: true,
    exclusive_medium: true,
};

pub fn drive<B: Backend>(
    s: &mut Storage<B>,
    m: &Map<'_>,
    auth: Trust<'_>,
    request: Request,
) -> Result<Outcome, Error> {
    let mut b = Boot::open(s, m, auth, request, LIMITS, 0)?;
    for tick in 0..=LIMITS.polls {
        if let Poll::Ready(r) = b.poll(tick, true) {
            return r;
        }
    }
    panic!()
}
