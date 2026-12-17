//! Emulator-only entry for check_qspi.py. No reset vector or board startup.
#![no_std]
#![no_main]

use fr8026d_chip::qspi::{Error, P25Q80, Partition};

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    stall()
}

extern "C" fn stall() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

// SAFETY: The replay linker script places these bytes outside the tested partition.
#[unsafe(link_section = ".sample")]
static XIP: [u8; 2] = [1, 2];

// SAFETY: The emulator is the only caller, with a dedicated SRAM stack and QSPI model.
#[unsafe(no_mangle)]
pub extern "C" fn replay(test: u32) -> u32 {
    // SAFETY: The model provides exclusive SRAM0 execution and a P25Q80 with no other users.
    let mut controller = unsafe { P25Q80::claim(stall) }.unwrap();
    let grant = Partition::new(0x3000..0x5000, &[0..0x3000, 0x5000..0x100000]).unwrap();
    // SAFETY: The model maps coherent XIP and excludes other bus masters for this grant.
    let mut part = unsafe { controller.mapped_partition(grant) }.unwrap();
    let source = [1, 2];
    for offset in [0x3000, 0x4fff] {
        assert_eq!(part.view(offset, 1), Ok(&[0xff][..]));
    }
    let result = match test {
        0 => part.erase_sector(0x3001),
        1 => part.program(0x30ff, &source),
        2 => part.program(0x3000, &XIP),
        3 => part.program(0x4fff, &source),
        4 => part.program(0x2fff, &source),
        5 => part.erase_sector(0x5000),
        6 => part.program(0x3000, &source),
        7 => part.program(0x4ffe, &source),
        8 => part.erase_sector(0x4000),
        _ => return 0,
    };
    if test >= 6 {
        return u32::from(result.is_ok());
    }
    u32::from(result == Err(Error::Bounds) && part.view(0x3000, 1) == Ok(&[0xff][..]))
}
