//! Shared no_std diagnostic logic. Only simulator register snapshots enter.
//! Results are evidence, never authorization for Flash reads or mutation.
use mh1902t_chip::peripherals::qspi::{
    Error, Fault, Geometry, Profile, Wait,
    discovery::{
        Baseline, Device, Discovery, Failure, Snapshot,
        registers::{Bank, Sample},
    },
};

pub const INPUT: usize = 85;
pub const OUTPUT: usize = 10;
const MAX: usize = (INPUT - 5) / 5;
const INVALID_RECEIPT: u32 = 21;
const INVALID_LENGTH: u32 = 22;

// Deliberately synthetic fixtures. No production identity or default policy.
static CASES: [Device<'static>; 3] = [
    Device::IdentityOnly([0xc2, 0x20, 19]),
    Device::Reviewed35(Profile {
        jedec: [0xc8, 0xac, 18],
        geometry: Geometry {
            capacity: 262_144,
            page: 256,
            sector: 4096,
        },
        status: [0, 0x42],
        protected: &[],
    }),
    Device::Reviewed35(Profile {
        jedec: [0xef, 0x5a, 19],
        geometry: Geometry {
            capacity: 524_288,
            page: 256,
            sector: 4096,
        },
        status: [4, 2],
        protected: &[],
    }),
];

fn code(error: Failure) -> u32 {
    match error {
        Failure::Baseline => 1,
        Failure::Catalog => 2,
        Failure::InvalidId => 3,
        Failure::UnknownId => 4,
        Failure::UnsupportedStatus => 5,
        Failure::Check(e) => match e {
            Error::Status => 6,
            Error::Identity => 7,
            Error::Sequence => 8,
            Error::Profile | Error::Protection => 9,
            Error::Budget => 10,
            Error::Timeout(wait) => match wait {
                Wait::Admission => 11,
                Wait::Cache => 12,
                Wait::Controller => 13,
                Wait::Completion => 14,
                Wait::Flash => 15,
            },
            Error::Port(fault) => match fault {
                Fault::Ownership => 16,
                Fault::Cache => 17,
                Fault::Fifo => 18,
                Fault::Controller => 19,
            },
            Error::Bounds | Error::Protected => 20,
        },
    }
}

fn exercise(
    input: &[u32; INPUT],
    bank: &mut Bank<'_>,
    first: &mut Option<[u8; 3]>,
) -> Result<Snapshot, u32> {
    let (baseline, catalog) = match input[3] {
        1 => (Baseline::Reviewed111, CASES.as_slice()),
        2 => (Baseline::Reviewed111, [].as_slice()),
        _ => (Baseline::Unverified, [].as_slice()),
    };
    let port = bank
        .claim()
        .map_err(|e| code(Failure::Check(Error::Port(e))))?;
    let mut probe =
        Discovery::new(port, baseline, catalog, input[0], input[1], input[2]).map_err(code)?;
    // 16 observations plus one read past a truncated trace. No unbounded loop
    // even if a future probe implementation loses its step budget.
    for n in 0..=MAX as u32 {
        let result = probe.step(input[0].wrapping_add(n));
        if result != Ok(None) {
            *first = probe.observed_jedec();
            if probe.step(input[0]) != result {
                return Err(INVALID_RECEIPT);
            }
            return result.map_err(code)?.ok_or(INVALID_RECEIPT);
        }
    }
    Err(INVALID_RECEIPT)
}

pub fn run(input: &[u32; INPUT]) -> [u32; OUTPUT] {
    let mut out = [0_u32; OUTPUT];
    out[0] = 0x5349_4d31;
    out[1] = INVALID_LENGTH;
    let Ok(length) = usize::try_from(input[4]) else {
        return out;
    };
    if length > MAX {
        return out;
    }
    out[1] = INVALID_RECEIPT;
    let samples: [Sample; MAX] = core::array::from_fn(|i| {
        let at = 5 + i * 5;
        Sample {
            flags: input[at],
            recheck: input[at + 1],
            tag: input[at + 2],
            frame: input[at + 3],
            data: input[at + 4],
        }
    });
    let mut bank = Bank::new(&samples[..length]);
    let mut first = None;
    match exercise(input, &mut bank, &mut first) {
        Err(reason) => out[1] = reason,
        Ok(snapshot) => {
            if first != Some(snapshot.jedec()) {
                return out;
            }
            out[1] = 0;
            out[4] = u32::from(u16::from_le_bytes(snapshot.status()));
            let geometry = snapshot.geometry();
            out[5] = geometry.capacity;
            out[6] = geometry.page;
            out[7] = geometry.sector;
        }
    }
    if let Some([a, b, c]) = first {
        out[2] = 1;
        out[3] = u32::from_le_bytes([a, b, c, 0]);
    }
    // Bank consumes at most MAX samples, including rejected frames.
    out[8] = bank.observed() as u32;
    out[9] = bank.issued();
    out
}
