//! Rev2 appendix 14 vectors, exercised over SWD only. No radio or Flash code.
use core::{
    hint::black_box,
    ptr::write_volatile,
    sync::atomic::{Ordering, fence},
};
use moteframe_wearable_protocol::{
    Authenticator, SoftwareAuth, Status,
    business::{BusinessBackend, DeviceRequest},
    endpoint::{DataQueue, Endpoint, Link, Product},
    history::{HistoryBackend, HistoryQuery, HistorySnapshot},
};

// The vector probe reserves the upper SRAM image window independently of the
// existing GATT and generic startup images.
core::arch::global_asm!(
    ".global __wearable_vectors_enabled",
    ".set __wearable_vectors_enabled, 1"
);

const DEVICE: [u8; 6] = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc];
const BATTERY: &[u8] = &[1, 2, 0x1b];
const CHALLENGE: &[u8] = &[
    0, 1, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e,
    0x1f, 0x8a,
];
const EXPECT_CHALLENGE: &[u8] = &[
    0, 1, 0, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d,
    0x2e, 0x2f, 0xe6,
];
const PROOF: &[u8] = &[
    0, 2, 0xd0, 0xa2, 0xe8, 0x3e, 0x97, 0x1d, 0xaf, 0x9a, 0xa5, 0x78, 0x5c, 0xf1, 0x5f, 0x1a, 0xff,
    0x1a, 0x05,
];

fn sequence(first: u8) -> [u8; 16] {
    let mut next = first;
    core::array::from_fn(|_| {
        let byte = next;
        next += 1;
        byte
    })
}

// Deterministic product readings are used only as inputs to the real dispatcher.
struct Bench;
impl BusinessBackend for Bench {
    fn device(&mut self, request: DeviceRequest, out: &mut [u8; 16]) -> Result<usize, Status> {
        match request {
            DeviceRequest::Battery => {
                out[..2].copy_from_slice(&[80, 0]);
                Ok(2)
            }
            DeviceRequest::SetTime {
                utc,
                offset_minutes,
            } => {
                out[..4].copy_from_slice(&utc.to_le_bytes());
                out[4..6].copy_from_slice(&offset_minutes.to_le_bytes());
                Ok(6)
            }
            DeviceRequest::Today => {
                out[..10].copy_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0, 3, 0]);
                Ok(10)
            }
            DeviceRequest::Latest { .. } => Err(Status::NoData),
            DeviceRequest::FindDevice { enabled } => {
                out[0] = u8::from(enabled);
                Ok(1)
            }
            _ => Err(Status::Unsupported),
        }
    }
}
impl HistoryBackend for Bench {
    fn open(&mut self, _: HistoryQuery) -> Result<HistorySnapshot, Status> {
        Ok(HistorySnapshot {
            generation: 9,
            high: 0,
            count: 0,
        })
    }
}
impl Product for Bench {
    fn end_session(&mut self) {}
    fn stop_raw_sampling(&mut self) {}
    fn discard_queued_data(&mut self, _: DataQueue) {}
}

const TEST_LINK: Link = Link {
    encrypted: true,
    control_notify: true,
    data_notify: true,
    att_mtu: 23,
    value_limit: 20,
};
fn check(
    session: &mut Endpoint,
    auth: &mut impl Authenticator,
    now: u64,
    request: &[u8],
    want: Option<&[u8]>,
) -> bool {
    let mut observed = None;
    let result = session.control(&mut Bench, auth, now, black_box(request), |reply| {
        observed = Some(Some(reply) == want);
        Ok(())
    });
    result.is_ok() && observed.unwrap_or(want.is_none())
}

fn check_business(
    session: &mut Endpoint,
    auth: &mut impl Authenticator,
    mark: &mut impl FnMut(bool),
) {
    mark(check(
        session,
        auth,
        5,
        &[0x1, 0x3, 0x0, 0xf1, 0x53, 0x65, 0xe0, 0x1, 0x99],
        Some(&[0x1, 0x3, 0x0, 0x0, 0xf1, 0x53, 0x65, 0xe0, 0x1, 0xa0]),
    ));
    mark(check(
        session,
        auth,
        5,
        &[0x2, 0x1, 0x2d],
        Some(&[
            0x2, 0x1, 0x0, 0x1, 0x0, 0x0, 0x0, 0x2, 0x0, 0x0, 0x0, 0x3, 0x0, 0x77,
        ]),
    ));
    mark(check(
        session,
        auth,
        5,
        &[0x3, 0x2, 0x1, 0x90],
        Some(&[0x3, 0x2, 0x6, 0x85]),
    ));
    mark(check(
        session,
        auth,
        5,
        &[0x3, 0x8, 0x1, 0x12],
        Some(&[0x3, 0x8, 0x9, 0x2a]),
    ));
    mark(check(
        session,
        auth,
        5,
        &[0x4, 0x1, 0x1, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x6d],
        Some(&[
            0x4, 0x1, 0x0, 0x9, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x84,
        ]),
    ));
    mark(check(
        session,
        auth,
        5,
        &[0x5, 0x5, 0x1, 0x86],
        Some(&[0x5, 0x5, 0x0, 0x1, 0x89]),
    ));
    mark(matches!(session.ota(&Bench, &[3]), Err(Status::Forbidden)));
}

pub(super) fn run(diagnostics: *mut u32) {
    let mut session = Endpoint::new();
    let mut auth = SoftwareAuth::new(DEVICE, black_box(sequence(0)), || Ok(sequence(0x20)));
    let mut bits = 0;
    let mut index = 0;
    let mut mark = |ok| {
        if ok {
            bits |= 1u32 << index;
        }
        index += 1;
    };
    mark(check(&mut session, &mut auth, 0, CHALLENGE, None));
    // This isolated self-test supplies both transport preconditions directly.
    session.update(&mut Bench, TEST_LINK);
    mark(check(
        &mut session,
        &mut auth,
        1,
        BATTERY,
        Some(&[1, 2, 1, 0x46]),
    ));
    mark(check(
        &mut session,
        &mut auth,
        2,
        CHALLENGE,
        Some(EXPECT_CHALLENGE),
    ));
    mark(check(
        &mut session,
        &mut auth,
        3,
        PROOF,
        Some(&[0, 2, 0, 0x2a]),
    ));
    mark(check(
        &mut session,
        &mut auth,
        4,
        BATTERY,
        Some(&[1, 2, 0, 80, 0, 0x42]),
    ));
    mark(check(&mut session, &mut auth, 5, &[1, 2, 0], None));
    check_business(&mut session, &mut auth, &mut mark);
    session.disconnect(&mut Bench);
    session.update(&mut Bench, TEST_LINK);
    mark(check(
        &mut session,
        &mut auth,
        6,
        PROOF,
        Some(&[0, 2, 2, 0x24]),
    ));
    mark(check(
        &mut session,
        &mut auth,
        7,
        CHALLENGE,
        Some(EXPECT_CHALLENGE),
    ));
    mark(check(
        &mut session,
        &mut auth,
        10_007,
        PROOF,
        Some(&[0, 2, 2, 0x24]),
    ));
    mark(check(
        &mut session,
        &mut auth,
        10_008,
        BATTERY,
        Some(&[1, 2, 1, 0x46]),
    ));
    fence(Ordering::Release);
    // SAFETY: Words 8–10 of the reserved 256-byte diagnostic block are aligned,
    // disjoint from the startup report, and exclusively written by this probe.
    unsafe {
        write_volatile(diagnostics.add(9), bits);
        write_volatile(diagnostics.add(10), index);
        write_volatile(diagnostics.add(8), u32::from_le_bytes(*b"WR02"));
    }
}
