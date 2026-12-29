//! Only used in the QEMU executable. Reject unexpected transactions.
use super::super::{fail, optional};
use super::{AtomicU32, Relaxed};

// The services integration profile exercises the base set (11..21).
// Reserve the extended interruption points for the driver-only image.
#[inline(always)]
fn fault() -> u32 {
    let case = super::fault();
    if cfg!(feature = "resources") && case > 21 {
        fail(38);
    }
    case
}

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
    0x4001_d008,
    0x4001_d00c,
];
static MEM: [AtomicU32; WORDS.len()] = [const { AtomicU32::new(0) }; WORDS.len()];
static I2C: AtomicU32 = AtomicU32::new(0);
static SPI: AtomicU32 = AtomicU32::new(0);
static STOPS: AtomicU32 = AtomicU32::new(0);
static FEEDS: AtomicU32 = AtomicU32::new(0);
// Constant shadow reads must not scan the table at run time. The MPS2
// reference region has only 12 KiB of usable image space after the ROM gap.
const fn index(addr: u32) -> usize {
    let mut i = 0;
    while i < WORDS.len() {
        if WORDS[i] == addr {
            return i;
        }
        i += 1;
    }
    WORDS.len()
}
macro_rules! shadow {
    ($addr:literal) => {
        MEM[const { index($addr) }].load(Relaxed)
    };
}
#[inline(never)]
fn slot(addr: u32) -> &'static AtomicU32 {
    MEM.get(index(addr)).unwrap_or_else(|| fail(38))
}
fn get(addr: u32) -> u32 {
    slot(addr).load(Relaxed)
}
#[inline(never)]
pub(super) fn read(a: u32) -> u32 {
    let case = fault();
    match a {
        0x4001_109c => shadow!(0x4001_106c),
        0x4001_1040 => 0,
        0x4001_1034 => match I2C.load(Relaxed) {
            0 => 0,
            _ if matches!(case, 11 | 25) => 0x40,
            1 if case == 17 => 0x200,
            3.. => 0x200,
            _ => 0,
        },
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
            1 if matches!(case, 18 | 32 | 34) => 0x2e,
            1 => 14,
            2 if case == 12 => 7,
            _ => 6,
        },
        0x4001_a034 => 0,
        0x4001_a060 if SPI.load(Relaxed) == 1 => {
            SPI.store(2, Relaxed);
            0xa5
        }
        0x4001_30c0 if case == 13 => 0,
        0x4001_c01c if matches!(case, 14 | 20 | 21 | 23 | 24 | 30) => 0,
        0x4001_c000 if case == 19 && get(a) == 1 => 3,
        0x4001_c000 if case == 22 => 1,
        0x4001_d010 if case != 29 => get(a) * 0x10001,
        0x4001_3058 if matches!(case, 27 | 33) && get(a) == 15 => 1,
        0x4001_a008 if case == 34 && super::super::DIAGNOSTIC.load(Relaxed) != 0 => fail(3),
        0x4001_a008 if case == 28 && get(a) != 0 => 2,
        0x4001_c000 if case == 16 && FEEDS.load(Relaxed) != 0 => 3,
        0x4000_800b => 0x17,
        0x4000_800d | 0x4000_800e => 255,
        0x4001_4004 => u32::from(shadow!(0x4001_4000) == 0x5e && !matches!(case, 15 | 26)),
        0x4001_400c => 512,
        _ => get(a),
    }
}
#[inline(never)]
pub(super) fn write(a: u32, v: u32) {
    let case = fault();
    match a {
        0x4001_c000 | 0x4001_c01c | 0x4001_c00c if case == 22 => fail(38),
        0x4001_3058 if v == 0 => {
            if case == 33 && get(a) == 15 {
                STOPS.fetch_add(1, Relaxed);
                fail(7);
            }
            if case == 30 && get(a) != 0 {
                fail(3);
            }
            STOPS.fetch_add(1, Relaxed);
            if !matches!(case, 20 | 21) {
                slot(a).store(0, Relaxed);
            }
        }
        // PB3 held low must abort setup before any enable or transfer.
        0x4001_a008 | 0x4001_a060 if case == 29 => fail(38),
        0x4001_a008 if case == 31 && v == 0 => {
            if get(a) != 0 {
                fail(38)
            }
            slot(a).store(1, Relaxed);
        }
        0x4001_a008 if case == 32 && v == 0 && get(a) != 0 => fail(7),
        0x4001_a008 if case == 24 && v == 0 && get(a) != 0 => {}
        0x4001_106c if case == 25 && v == 0 && get(a) != 0 => {}
        0x4001_4000 if case == 26 && v == 0x11e && get(a) == 0x5e => {}
        0x4001_f00c if matches!(v, 0x40000 | 0x100 | 0x4000_0000) => {}
        0x4001_d014 if matches!(v, 8 | 0x80000) => slot(0x4001_d010).store(v & 8, Relaxed),
        0x4001_1010 => match (I2C.fetch_add(1, Relaxed), v) {
            (0, 0x100) | (2, 0x300) => {}
            _ => fail(38),
        },
        0x4001_a060 if v == 255 && shadow!(0x4001_d010) == 0 => SPI.store(1, Relaxed),
        0x4001_c00c if v == 0x76 => {
            FEEDS.fetch_add(1, Relaxed);
        }
        _ => slot(a).store(v, Relaxed),
    }
}
pub(super) fn check() {
    optional::check_samples();
    if cfg!(feature = "i2c")
        && (I2C.load(Relaxed) != 4 || shadow!(0x4001_1004) != 0x48 || shadow!(0x4001_106c) != 0)
        || cfg!(feature = "spi")
            && (SPI.load(Relaxed) != 2 || shadow!(0x4001_d010) != 8 || shadow!(0x4001_a014) != 24)
        || cfg!(feature = "pwm")
            && (shadow!(0x4001_3050) != 17_999
                || shadow!(0x4001_30c0) != 5_999
                || shadow!(0x4001_3058) != 15)
        || cfg!(feature = "watchdog")
            && (FEEDS.load(Relaxed) != 2 || shadow!(0x4001_c01c) != 72_000_000)
        || cfg!(feature = "adc") && (shadow!(0x4001_4000) != 0x11e || shadow!(0x4001_4018) != 0x17)
    {
        fail(38)
    }
}

/// Send raw shadows, not the injected read values, to the independent checker.
/// One fixed-width line keeps the assertions out of MPS2 instruction RAM.
#[cfg(all(feature = "pwm", feature = "watchdog"))]
pub(super) fn report() {
    static FIELDS: [&AtomicU32; 17] = [
        &super::super::DIAGNOSTIC,
        &optional::CLEANUP,
        &MEM[index(0x4001_106c)],
        &MEM[index(0x4001_a008)],
        &MEM[index(0x4001_d010)],
        &MEM[index(0x4001_4000)],
        &MEM[index(0x4001_3058)],
        &STOPS,
        &super::SHUTDOWNS,
        &super::ALT,
        &MEM[index(0x4001_d008)],
        &MEM[index(0x4001_d00c)],
        &MEM[index(0x4001_c000)],
        &MEM[index(0x4001_c01c)],
        &FEEDS,
        &super::MODE,
        &super::TX,
    ];
    // Stream one word per call. A full-line scratch array would also
    // pull a bulk clear routine into the limited MPS2 instruction memory.
    let mut line = [0u8; 10];
    for (index, field) in FIELDS.iter().enumerate() {
        let mut value = field.load(Relaxed);
        for digit in line[..8].iter_mut().rev() {
            *digit = b"0123456789abcdef"[(value & 15) as usize];
            value >>= 4;
        }
        if index == FIELDS.len() - 1 {
            line[8] = b'\n';
        }
        // SAFETY: QEMU reads this live NUL-terminated field synchronously.
        unsafe {
            core::arch::asm!("bkpt #0xab", inout("r0")4u32=>_,inout("r1")line.as_ptr()=>_,options(nostack));
        }
    }
}
