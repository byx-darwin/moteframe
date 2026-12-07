//! SRAM-only LE 1M passive scan probe for the FR8029D EVB.
#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    num::NonZeroU16,
    panic::PanicInfo,
    ptr::{read_volatile, write_volatile},
};
use fr8029d_chip::radio::{
    self,
    passive_probe::{ScanEvent, advertises_uuid128, run_passive_probe},
    scanner::PassiveScanWindow,
};

global_asm!(include_str!("startup.s"));
global_asm!(
    include_str!("../../../runtimes/cortex-m/compact_memory.s"),
    options(raw)
);

const ADDRESS: [u8; 6] = [0xcd, 0x1f, 0x86, 0xe2, 0xc4, 0xc0];
// Also used by the Mac test peripheral.
const TEST_SERVICE: [u8; 16] = 0x2f8029d2_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes();

unsafe extern "C" {
    static mut __diagnostics_start: [u32; 64];
}

fn diagnostic(index: usize, value: u32) {
    // SAFETY: Constant indices refer to the dedicated linker-reserved diagnostics region.
    unsafe {
        write_volatile(
            (&raw mut __diagnostics_start).cast::<u32>().add(index),
            value,
        );
    };
}

fn count(index: usize) {
    // SAFETY: Only this foreground writes the bounded counter indices.
    let previous =
        unsafe { read_volatile((&raw const __diagnostics_start).cast::<u32>().add(index)) };
    diagnostic(index, previous.saturating_add(1));
}

#[unsafe(no_mangle)]
extern "C" fn fr8029d_probe_main(boot_vtor: u32) -> ! {
    for index in 0..12 {
        diagnostic(index, 0);
    }
    diagnostic(0, u32::from_le_bytes(*b"FS1M"));
    diagnostic(1, 1);
    diagnostic(9, boot_vtor);
    let result = if boot_vtor == fr8029d_bringup::XIP_ENTRY {
        // SAFETY: The debug SRAM entry masked interrupts and owns RF and QSPI trim access.
        unsafe { radio::initialize::<false, false>() }.and_then(|()| run_scan())
    } else {
        Err(2)
    };
    diagnostic(1, result.map_or_else(|code| code, |()| 6));
    park()
}

#[inline(never)]
fn run_scan() -> Result<(), u32> {
    let scan = PassiveScanWindow::new(20, NonZeroU16::MAX).ok_or(20_u32)?;
    let windows = NonZeroU16::new(1024).ok_or(20_u32)?;
    // SAFETY: Initialization reset the scheduler. The SRAM foreground is
    // the exclusive owner of the baseband and Packet RAM with IRQs masked.
    let result = unsafe { run_passive_probe(scan, ADDRESS, windows, report_scan) };
    if result.is_err() {
        // SAFETY: Reset stops the incomplete event before parking.
        if let Err(code) = unsafe { radio::configure_baseband() } {
            diagnostic(11, code);
        }
    }
    result.map_err(|error| error as u32)
}

fn report_scan(event: ScanEvent<'_>) {
    match event {
        ScanEvent::Submitted => count(2),
        ScanEvent::Completed => count(3),
        ScanEvent::End { status, flags } => {
            diagnostic(7, status);
            diagnostic(10, u32::from(flags));
        }
        ScanEvent::Fault(value) => diagnostic(8, value),
        ScanEvent::Packet(Some(report)) => {
            count(4);
            if advertises_uuid128(report.data, &TEST_SERVICE) {
                count(5);
            }
        }
        ScanEvent::Packet(None) => count(6),
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    park()
}

fn park() -> ! {
    loop {
        // SAFETY: Startup leaves interrupts masked and the standalone probe has returned.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}
