//! Cortex-M33 supervisor for a product-selected FR8026D XIP application layout.
use super::CAPACITY;
use super::ota::{BootStore, BootTarget, Error, Image, manifest, select_boot};
use core::ops::Range;

const XIP: u32 = 0x1000_0000;
const SRAM: Range<u32> = 0x2000_0000..0x2001_8000;
// FR802x SDK startup: 16 exception vectors and 51 external IRQs.
const VECTOR_BYTES: u32 = (16 + 51) * 4;
const VTOR_ALIGNMENT: u32 = 512;

/// Initial words read from the authenticated application image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vectors {
    /// Aligned vector address in the XIP window.
    pub table: u32,
    /// Aligned initial application stack pointer.
    pub stack: u32,
    /// Slot-local Thumb reset vector.
    pub reset: u32,
}

/// Board-allowed mapped application bytes and stack RAM, both end-exclusive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BootMap {
    executable: Range<u32>,
    stack: Range<u32>,
}

impl BootMap {
    /// Select the product's executable range within P25Q80 DAC and the
    /// powered, application-owned stack interval within the 96 KiB SRAM.
    ///
    /// # Errors
    /// Rejects reversed, empty, overflowing or out-of-chip address windows.
    pub fn new(executable: Range<u32>, stack: Range<u32>) -> Result<Self, Error> {
        if executable.is_empty()
            || executable.start < XIP
            || executable.end > XIP + CAPACITY
            || stack.is_empty()
            || stack.start < SRAM.start
            || stack.end > SRAM.end
            || !stack.start.is_multiple_of(8)
            || !stack.end.is_multiple_of(8)
        {
            return Err(Error::Invalid);
        }
        Ok(Self { executable, stack })
    }

    fn span(&self, image: Image) -> Result<Range<u32>, Error> {
        let table = XIP + image.area.start;
        let length = image.length();
        let end = table.checked_add(length).ok_or(Error::Invalid)?;
        if !image.fits()
            || !table.is_multiple_of(VTOR_ALIGNMENT)
            || length < VECTOR_BYTES + 2
            || table < self.executable.start
            || end > self.executable.end
        {
            return Err(Error::Invalid);
        }
        Ok(table..end)
    }

    /// Check the initial vectors before erasing or booting an image. Use this
    /// in [`super::ota::BoardPolicy::first_page`] alongside product header checks.
    ///
    /// # Errors
    /// Rejects missing vectors, invalid MSP, a non-Thumb or out-of-image reset,
    /// and entries targeting the vector table itself.
    pub fn vectors(&self, image: Image, header: &[u8]) -> Result<Vectors, Error> {
        let span = self.span(image)?;
        let first = header.get(..8).ok_or(Error::Invalid)?;
        let stack = u32::from_le_bytes([first[0], first[1], first[2], first[3]]);
        let reset = u32::from_le_bytes([first[4], first[5], first[6], first[7]]);
        if !stack.is_multiple_of(8)
            || stack <= self.stack.start
            || stack > self.stack.end
            || reset & 1 == 0
            || !(span.start + VECTOR_BYTES..=span.end - 2).contains(&(reset & !1))
        {
            return Err(Error::Invalid);
        }
        Ok(Vectors {
            table: span.start,
            stack,
            reset,
        })
    }

    /// Verify the complete image length, CRC, SHA-256 and slot-bound vectors.
    /// Authenticate the descriptor independently before trusting this result.
    ///
    /// # Errors
    /// Rejects incompatible vectors or any mismatch with the supplied manifest.
    pub fn verify(&self, image: Image, bytes: &[u8]) -> Result<Vectors, Error> {
        let vectors = self.vectors(image, bytes)?;
        if bytes.len() != image.length() as usize || manifest(bytes) != Some(image.manifest) {
            return Err(Error::Invalid);
        }
        Ok(vectors)
    }
}

/// Select a verified target and configure its reset watchdog. Pass a watchdog
/// operation that sets and checks the requested enabled state. A failed arm
/// is ambiguous: disarm and resolve the persisted attempt to the confirmed
/// slot before continuing. Each path performs a bounded number of operations.
///
/// # Errors
/// Rejects unavailable media, bad images or an indeterminate watchdog state.
pub fn prepare_boot(
    store: &mut impl BootStore,
    mut verify: impl FnMut(Image) -> Result<(), Error>,
    mut set_watchdog: impl FnMut(bool) -> bool,
) -> Result<BootTarget, Error> {
    if !set_watchdog(false) {
        return Err(Error::Media);
    }
    let target = select_boot(store, &mut verify)?;
    if matches!(target, BootTarget::Trial(_)) && !set_watchdog(true) {
        if !set_watchdog(false) {
            return Err(Error::Media);
        }
        // The attempt was durable before the failed arm. Avoid a second trial
        // if the board's exclusive journal contract has been violated.
        let fallback = select_boot(store, verify)?;
        if matches!(fallback, BootTarget::Confirmed(_)) {
            return Ok(fallback);
        }
        return Err(Error::Invalid);
    }
    Ok(target)
}

#[cfg(all(target_arch = "arm", feature = "boot-watchdog"))]
pub use hardware::{boot_verified, confirm_running};

#[cfg(all(target_arch = "arm", feature = "boot-watchdog"))]
mod hardware {
    use super::*;
    use crate::boot_watchdog;
    use core::{
        arch::asm,
        convert::Infallible,
        ptr::{read_volatile, write_volatile},
    };
    const VTOR: *mut u32 = 0xe000_ed08 as *mut u32;

    fn privileged_thread() -> bool {
        let (ipsr, control, faultmask): (u32, u32, u32);
        // SAFETY: Reading special registers has no side effects.
        unsafe {
            asm!("mrs {}, IPSR", "mrs {}, CONTROL", "mrs {}, FAULTMASK",
            out(reg) ipsr, out(reg) control, out(reg) faultmask, options(nomem, nostack, preserves_flags));
        }
        ipsr == 0 && control & 1 == 0 && faultmask == 0
    }

    unsafe fn sram_vectors(table: u32) -> bool {
        if !table.is_multiple_of(VTOR_ALIGNMENT)
            || !(SRAM.start..=SRAM.end - VECTOR_BYTES).contains(&table)
        {
            return false;
        }
        // SAFETY: The caller guarantees the table's bank is powered and readable.
        // NMI and HardFault can run even inside the masked mutation window.
        [2, 3].into_iter().all(|i| {
            // SAFETY: Aligned word inside the checked table.
            let handler = unsafe { read_volatile((table + i * 4) as *const u32) };
            handler & 1 == 1 && SRAM.contains(&(handler & !1))
        })
    }

    unsafe fn verify_xip(map: &BootMap, image: Image) -> Result<Vectors, Error> {
        let span = map.span(image)?;
        // SAFETY: The exclusive supervisor supplies an enabled, readable DAC
        // mapping. The checked range excludes peripherals and escapes from the slot.
        let bytes = unsafe {
            core::slice::from_raw_parts(span.start as *const u8, image.length() as usize)
        };
        map.verify(image, bytes)
    }

    /// Enter the selected verified image after setting VTOR, MSP and reset PC
    /// in the same Cortex-M33 security state. Returns only on rejection.
    ///
    /// # Safety
    /// Call in privileged Thread mode from SRAM, with powered, initialized SRAM
    /// vectors/fault paths, QSPI idle, and exclusive QSPI/cache/PMU ownership.
    /// Supply the board's actual address ranges and journal. Exclude DMA, other
    /// hardware masters, debugger and competing tasks until handoff. Confirm a
    /// working PMU reset route and watchdog clock before allowing trial images.
    /// `authorize` must independently authorize the board, slot and full manifest.
    /// The new reset handler must initialize its stack limit and execution environment.
    ///
    /// # Errors
    /// Reports invalid execution context, image, journal or watchdog state.
    pub unsafe fn boot_verified(
        store: &mut impl BootStore,
        map: &BootMap,
        mut authorize: impl FnMut(Image) -> Result<(), Error>,
    ) -> Result<Infallible, Error> {
        // SAFETY: Caller supplies a powered SRAM vector table for QSPI mutation.
        if !privileged_thread() || !unsafe { sram_vectors(read_volatile(VTOR)) } {
            return Err(Error::Invalid);
        }
        let target = prepare_boot(
            store,
            |image| {
                authorize(image)?;
                // SAFETY: Flash is idle and the supervisor excludes competing access.
                unsafe { verify_xip(map, image) }.map(|_| ())
            },
            |enable| {
                // SAFETY: Caller owns the qualified PMU and the NOR command has ended.
                unsafe {
                    if enable {
                        boot_watchdog::arm()
                    } else {
                        boot_watchdog::disarm()
                    }
                }
            },
        )?;
        let image = match target {
            BootTarget::Confirmed(image) | BootTarget::Trial(image) => image,
        };
        let addr = map.span(image)?.start;
        // SAFETY: Hash, stack and entry were checked. Journal mutations only
        // touched disjoint sectors; mapped bytes stay immutable until the branch.
        unsafe { boot_watchdog::handoff(addr) }
    }

    /// Confirm the executing trial after successful product self-tests, then
    /// release its watchdog. A retry after durable confirmation is idempotent.
    ///
    /// # Safety
    /// Supply the actual independently authorized running descriptor. Enter
    /// in privileged Thread mode with VTOR still pointing at the
    /// application's slot. `ram_vectors` and every reachable handler/stack
    /// must be powered, initialized and remain wholly in SRAM. Exclude DMA,
    /// concurrent PMU/QSPI/cache clients and debugger access. Journal callbacks
    /// must execute all bus-busy paths in SRAM and return normally with XIP coherent
    /// and ready. An XIP caller uses the guarded P25Q80 XIP adapter.
    ///
    /// # Errors
    /// Reports failed verification, wrong executing slot, journal or watchdog.
    pub unsafe fn confirm_running(
        store: &mut impl BootStore,
        map: &BootMap,
        image: Image,
        ram_vectors: u32,
    ) -> Result<(), Error> {
        let app = map.span(image)?.start;
        if !privileged_thread() {
            return Err(Error::Invalid);
        }
        // SAFETY: Caller provides live VTOR and powered SRAM for the temporary table.
        if !unsafe { read_volatile(VTOR) == app && sram_vectors(ram_vectors) } {
            return Err(Error::Invalid);
        }
        // SAFETY: Exclusive ownership covers the exact mapped image during verification.
        unsafe { verify_xip(map, image) }?;
        let previous: u32;
        // SAFETY: Caller owns exception routing, both tables and all SRAM paths.
        unsafe {
            asm!("mrs {}, PRIMASK","cpsid i",out(reg) previous,options(nostack,preserves_flags));
            write_volatile(VTOR, ram_vectors);
            asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
        }
        let result = super::super::ota::confirm_trial(store, image);
        // SAFETY: Every journal operation returned with XIP and protection restored.
        unsafe {
            write_volatile(VTOR, app);
            asm!("dsb sy","isb sy","msr PRIMASK, {}",in(reg) previous,options(nostack,preserves_flags));
        }
        result?;
        // SAFETY: Only after durable confirmation, release the exclusive PMU watchdog.
        if unsafe { boot_watchdog::disarm() } {
            Ok(())
        } else {
            Err(Error::Media)
        }
    }
}
