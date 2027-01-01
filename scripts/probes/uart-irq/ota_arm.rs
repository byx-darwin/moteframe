//! Cortex-M3 replay in the foreground or the FreeRTOS worker.
use super::{LAYOUT_PAYLOAD, exit};
use crate::ota::{Case, exercise};
use moteframe_ota::durable::Error;

// A short candidate linked to the configured target, not the replay address.
const ORIGIN: u32 = 0x0101_0000;
static CANDIDATE: [u8; 4611] = {
    let mut raw = [0x29; 4611];
    let mut i = 0;
    while i < 196 {
        raw[i] = 0;
        i += 1;
    }
    let stack = 0x2001_0000u32.to_le_bytes();
    let reset = (ORIGIN + 197).to_le_bytes();
    i = 0;
    while i < 4 {
        raw[i] = stack[i];
        raw[i + 4] = reset[i];
        i += 1;
    }
    raw
};

pub(super) fn run() {
    let flags = core::hint::black_box(&LAYOUT_PAYLOAD);
    let case = match &flags[2..5] {
        [0xa5, 0xa5, 0xa5] => Case::Normal,
        [0, 0xa5, 0xa5] => Case::Corrupt,
        [0xa5, 0, 0xa5] => Case::Cut,
        [0xa5, 0xa5, 0] => Case::WrongRelease,
        _ => panic!(),
    };
    match (case, exercise::<16_384>(ORIGIN, &CANDIDATE, case)) {
        (Case::Normal, Ok((33, _))) => {}
        (Case::Corrupt, Err(Error::Verify)) => exit(c"FAIL OTA digest\n", false),
        (Case::Cut, Err(Error::Uncertain)) => exit(c"FAIL OTA uncertain\n", false),
        (Case::WrongRelease, Err(Error::Identity)) => exit(c"FAIL OTA identity\n", false),
        _ => panic!(),
    }
}
