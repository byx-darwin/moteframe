//! Exclusive FR8029D flash access for the layout-v2 boot journal.

use core::{arch::asm, ptr::write_volatile};

use fr8029d_chip::{
    boot_watchdog,
    qspi::{Error, QspiFlash},
};

use crate::{
    boot_journal::{self, Medium},
    boot_policy::{BOOT_STATE_A, BOOT_STATE_B, Slot},
};

const VTOR: *mut u32 = 0xe000_ed08 as *mut u32;

#[repr(align(512))]
struct FaultVectors([u32; 80]);

static mut FLASH_VECTORS: FaultVectors = FaultVectors([0; 80]);

#[unsafe(link_section = ".ramfunc.boot_stall")]
pub(crate) extern "C" fn stall() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Flash offset guard for boot records.
#[derive(Debug)]
pub struct JournalFlash<'a>(pub(crate) &'a mut QspiFlash);

fn journal_span(offset: u32, count: usize) -> bool {
    [BOOT_STATE_A, BOOT_STATE_B].into_iter().any(|range| {
        range.contains(&offset)
            && u32::try_from(count).is_ok_and(|count| count <= range.end - offset)
    })
}

impl Medium for JournalFlash<'_> {
    type Error = Error;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        if !journal_span(offset, bytes.len()) {
            return Err(Error::Bounds);
        }
        self.0.read(offset, bytes)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        if offset != BOOT_STATE_A.start && offset != BOOT_STATE_B.start {
            return Err(Error::Bounds);
        }
        self.0.erase_sector(offset)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        if !journal_span(offset, bytes.len()) {
            return Err(Error::Bounds);
        }
        self.0.program(offset, bytes)
    }
}

/// Expose the two journal sectors with Flash commands and fault vectors in SRAM.
///
/// # Safety
/// Run in privileged Thread mode before radio, DMA or other Flash users start.
/// The startup code must have initialized SRAM. Keep debugger bus accesses
/// disabled during Flash commands. The callback must return without unwinding.
pub unsafe fn with_journal<T>(use_journal: impl FnOnce(&mut JournalFlash<'_>) -> T) -> Option<T> {
    // SAFETY: The boot caller owns both Flash and the exception-vector window.
    unsafe {
        with_flash_vectors(|| {
            QspiFlash::claim_boot_journal(stall)
                .ok()
                .map(|mut flash| use_journal(&mut JournalFlash(&mut flash)))
        })
    }
}

/// Run a bounded Flash operation with SRAM fault vectors and masked IRQs.
///
/// The caller owns the Flash and vector window. The operation must restore
/// XIP before returning and must not unwind.
pub(crate) unsafe fn with_flash_vectors<T>(operation: impl FnOnce() -> T) -> T {
    // SAFETY: The caller owns the vector and Flash access windows. All
    // maskable exceptions stay disabled across the entire callback.
    let (previous_mask, previous_vtor) = unsafe {
        let mask: u32;
        asm!("mrs {mask}, PRIMASK", "cpsid i", mask = out(reg) mask, options(nostack));
        let base = (&raw mut FLASH_VECTORS.0).cast::<u32>();
        let old = VTOR.read_volatile();
        write_volatile(base, (old as *const u32).read_volatile());
        for index in 1..80 {
            write_volatile(base.add(index), stall as *const () as u32);
        }
        write_volatile(VTOR, base as u32);
        asm!("dsb sy", "isb sy", options(nostack));
        (mask, old)
    };
    let result = operation();
    // SAFETY: Every command returned with the controller available for XIP.
    unsafe {
        write_volatile(VTOR, previous_vtor);
        asm!("dsb sy", "isb sy", "msr PRIMASK, {mask}", mask = in(reg) previous_mask,
             options(nostack));
    }
    result
}

/// Confirm the executing trial after the application completes local startup.
///
/// # Safety
/// Same exclusive hardware context as [`with_journal`]. VTOR must refer
/// to the actual application, before temporary relocation.
#[must_use]
pub unsafe fn confirm_running() -> bool {
    // SAFETY: The caller supplies the actual executing VTOR.
    let address = unsafe { VTOR.read_volatile() };
    let Some(slot) = [Slot::A, Slot::B]
        .into_iter()
        .find(|slot| slot.xip_address() == address)
    else {
        return false;
    };
    // SAFETY: Both users run in the same exclusive startup window.
    let confirmed = unsafe {
        with_journal(|flash| {
            let Ok(Some(record)) = boot_journal::load(flash) else {
                return false;
            };
            if record.state.confirmed().slot() == slot {
                return true;
            }
            let Ok(state) = record.state.confirm(slot) else {
                return false;
            };
            boot_journal::append(flash, Some(record), state).is_ok()
        })
    } == Some(true);
    // SAFETY: The journal window has ended and PMU access is exclusive.
    confirmed && unsafe { boot_watchdog::disarm() }
}
