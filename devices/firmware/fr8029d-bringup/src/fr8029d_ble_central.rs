//! Standalone, single-peer LE 1M Central verification image in FR8029D SRAM.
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
    central_probe::{Diagnostics, TrialRequest, run_trial_with_extended_initiation},
};

global_asm!(include_str!("startup.s"));
global_asm!(
    include_str!("../../../runtimes/cortex-m/compact_memory.s"),
    options(raw)
);

const LOCAL: [u8; 6] = [0xcd, 0x1f, 0x86, 0xe2, 0xc4, 0xc0];
const COMMAND: u32 = u32::from_le_bytes(*b"TX1M");
const STOP: u32 = u32::from_le_bytes(*b"STOP");
const COMMAND_WORD: usize = 16;
const CANCEL_WORD: usize = 21;
// The qualified FR8029D profile uses a 40 us base and 7 us LE 1M correction.
const LE_1M_RX_DELAY_US: NonZeroU16 = NonZeroU16::MIN.saturating_add(46);

unsafe extern "C" {
    static mut __diagnostics_start: [u32; 64];
}

fn diagnostic(index: usize, value: u32) {
    // SAFETY: Only bounded command and diagnostic indices are used by this probe.
    unsafe {
        write_volatile(
            (&raw mut __diagnostics_start).cast::<u32>().add(index),
            value,
        );
    };
}

fn mailbox(index: usize) -> u32 {
    // SAFETY: The debugger uses the same reserved region and aligned words.
    unsafe { read_volatile((&raw const __diagnostics_start).cast::<u32>().add(index)) }
}

struct Debugger;
impl Diagnostics for Debugger {
    fn load(&self, index: usize) -> u32 {
        mailbox(index)
    }

    fn store(&self, index: usize, value: u32) {
        diagnostic(index, value);
    }

    fn should_cancel(&self) -> bool {
        mailbox(CANCEL_WORD) == STOP
    }
}

#[unsafe(no_mangle)]
extern "C" fn fr8029d_probe_main(boot_vtor: u32) -> ! {
    diagnostic(9, boot_vtor);
    if boot_vtor != fr8029d_bringup::XIP_ENTRY {
        diagnostic(1, 2);
        park();
    }
    if mailbox(COMMAND_WORD) == COMMAND {
        // SAFETY: The SRAM startup masks interrupts and owns the calibrated EVB radio.
        if let Err(code) = unsafe { radio::initialize::<false, false>() } {
            diagnostic(1, code);
            park();
        }
    }
    run_central();
    park()
}

#[inline(never)]
fn run_central() {
    diagnostic(0, u32::from_le_bytes(*b"FC1M"));
    diagnostic(1, 1);
    for index in (2..=8).chain(10..=14).chain(22..=26) {
        diagnostic(index, 0);
    }
    let status = match take_request() {
        Ok(request) => {
            // SAFETY: The standalone probe owns the initialized radio with IRQs masked.
            let result = unsafe {
                run_trial_with_extended_initiation(&request, LE_1M_RX_DELAY_US, &Debugger)
            };
            let status = result.map_or_else(|error| error, |()| 6);
            // SAFETY: This probe owns the radio until reset, including after a fault
            // or cancellation while a descriptor is still hardware-owned.
            match unsafe { radio::configure_baseband() } {
                Ok(()) => status,
                Err(code) => {
                    diagnostic(11, code);
                    code
                }
            }
        }
        Err(code) => code,
    };
    diagnostic(CANCEL_WORD, 0);
    diagnostic(1, status);
}

fn take_request() -> Result<TrialRequest, u32> {
    let command = mailbox(COMMAND_WORD);
    let peer_low = mailbox(17).to_le_bytes();
    let [peer_upper_lo, peer_upper_hi, peer_random, reserved] = mailbox(18).to_le_bytes();
    let access_address = mailbox(19);
    let crc_init = mailbox(20);
    for index in COMMAND_WORD..=20 {
        diagnostic(index, 0);
    }
    let peer = [
        peer_low[0],
        peer_low[1],
        peer_low[2],
        peer_low[3],
        peer_upper_lo,
        peer_upper_hi,
    ];
    if command != COMMAND || reserved != 0 || peer_random > 1 || peer == LOCAL || peer == [0; 6] {
        return Err(21);
    }
    TrialRequest::new(LOCAL, peer, peer_random == 1, access_address, crc_init)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    park()
}

fn park() -> ! {
    loop {
        // SAFETY: Standalone SRAM startup left CPU interrupts masked.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}
