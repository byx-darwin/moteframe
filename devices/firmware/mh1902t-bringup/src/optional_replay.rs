//! Only used in the QEMU executable. Reject unexpected transactions.
use super::super::{fail, optional};
use super::{AtomicU32, Relaxed, fault};

const WORDS: &[u32] = &[
    0x4001_1000,
    0x4001_1004,
    0x4001_1014,
    0x4001_1018,
    0x4001_1030,
    0x4001_106c,
    0x4001_107c,
    0x4001_10a0,
    0x4001_d010,
    0x4001_d018,
    0x4001_d01c,
    0x4001_d184,
    0x4001_f018,
    0x4001_a000,
    0x4001_a008,
    0x4001_a010,
    0x4001_a014,
    0x4001_a02c,
    0x4001_3050,
    0x4001_3058,
    0x4001_30c0,
    0x4001_4000,
    0x4001_4008,
    0x4001_4018,
    0x4001_c000,
    0x4001_c01c,
];
static MEM: [AtomicU32; WORDS.len()] = [const { AtomicU32::new(0) }; WORDS.len()];
static I2C: AtomicU32 = AtomicU32::new(0);
static SPI: AtomicU32 = AtomicU32::new(0);
static FEEDS: AtomicU32 = AtomicU32::new(0);
fn slot(addr: u32) -> &'static AtomicU32 {
    let i = WORDS
        .iter()
        .position(|&r| r == addr)
        .unwrap_or_else(|| fail(38));
    &MEM[i]
}
fn get(addr: u32) -> u32 {
    slot(addr).load(Relaxed)
}
pub(super) fn read(a: u32) -> u32 {
    match a {
        0x4001_109c => get(0x4001_106c),
        0x4001_1040 => 0,
        0x4001_1034 if I2C.load(Relaxed) > 0 && fault() == 11 => 0x40,
        0x4001_1034 if I2C.load(Relaxed) == 1 && fault() == 17 => 0x200,
        0x4001_1034 if I2C.load(Relaxed) >= 3 => 0x200,
        0x4001_1034 => 0,
        0x4001_1080 => 1,
        0x4001_1070 => {
            if I2C.load(Relaxed) & 1 != 0 {
                14
            } else {
                6
            }
        }
        0x4001_1010 => match I2C.fetch_add(1, Relaxed) {
            1 => 0x12,
            3 => 0x34,
            _ => fail(38),
        },
        0x4001_a028 => match SPI.load(Relaxed) {
            1 if fault() == 18 => 0x2e,
            1 => 14,
            2 if fault() == 12 => 7,
            _ => 6,
        },
        0x4001_a034 => 0,
        0x4001_a060 if SPI.load(Relaxed) == 1 => {
            SPI.store(2, Relaxed);
            0xa5
        }
        0x4001_30c0 if fault() == 13 => 0,
        0x4001_c01c if fault() == 14 => 0,
        0x4001_c000 if fault() == 16 && FEEDS.load(Relaxed) != 0 => 3,
        0x4000_800b => 0x17,
        0x4000_800d | 0x4000_800e => 255,
        0x4001_4004 => u32::from(get(0x4001_4000) == 0x5e && fault() != 15),
        0x4001_400c => 512,
        _ => get(a),
    }
}
pub(super) fn write(a: u32, v: u32) {
    match a {
        0x4001_f00c if matches!(v, 0x40000 | 0x100 | 0x4000_0000) => {}
        0x4001_d014 if matches!(v, 8 | 0x80000) => slot(0x4001_d010).store(v & 8, Relaxed),
        0x4001_1010 => match (I2C.fetch_add(1, Relaxed), v) {
            (0, 0x100) | (2, 0x300) => {}
            _ => fail(38),
        },
        0x4001_a060 if v == 255 && get(0x4001_d010) == 0 => SPI.store(1, Relaxed),
        0x4001_c00c if v == 0x76 => {
            FEEDS.fetch_add(1, Relaxed);
        }
        _ => slot(a).store(v, Relaxed),
    }
}
pub(super) fn check() {
    optional::check_samples();
    if cfg!(feature = "i2c")
        && (I2C.load(Relaxed) != 4 || get(0x4001_1004) != 0x48 || get(0x4001_106c) != 0)
        || cfg!(feature = "spi")
            && (SPI.load(Relaxed) != 2 || get(0x4001_d010) != 8 || get(0x4001_a014) != 24)
        || cfg!(feature = "pwm")
            && (get(0x4001_3050) != 17_999 || get(0x4001_30c0) != 5_999 || get(0x4001_3058) != 15)
        || cfg!(feature = "watchdog")
            && (FEEDS.load(Relaxed) != 2 || get(0x4001_c01c) != 72_000_000)
        || cfg!(feature = "adc") && (get(0x4001_4000) != 0x11e || get(0x4001_4018) != 0x17)
    {
        fail(38)
    }
}
