//! Exclusive QSPI0 access with SRAM commands and SRAM exception vectors.
use core::{arch::asm, ptr::write_volatile};
use fr8029dp_chip::qspi::{self, QspiFlash};
use moteframe_ota::{Error, Medium};

const VTOR: *mut u32 = 0xe000_ed08 as *mut u32;

pub(super) fn vector_table() -> u32 {
    // SAFETY: Read the aligned Cortex-M33 register while XIP is mapped.
    unsafe { VTOR.read_volatile() }
}

#[repr(align(512))]
struct Vectors([u32; 80]);

static mut VECTORS: Vectors = Vectors([0; 80]);

#[unsafe(link_section = ".ramfunc.dp_ota_stall")]
extern "C" fn stall() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

// The supervisor owns startup, and the application serializes foreground
// updates. No other task shares QSPI0, vectors or cache. The SRAM routine restores XIP before returning.
fn with_sram_vectors<T>(operation: impl FnOnce() -> T) -> T {
    // SAFETY: This is the only Flash owner. The current vector table is readable
    // before the command, and all exceptions are masked or diverted to SRAM.
    let (mask, old) = unsafe {
        let mask: u32;
        asm!("mrs {mask}, PRIMASK", "cpsid i", mask=out(reg) mask, options(nostack));
        let old = VTOR.read_volatile();
        let scratch = (&raw mut VECTORS.0).cast::<u32>();
        scratch.write_volatile((old as *const u32).read_volatile());
        for index in 1..80 {
            scratch.add(index).write_volatile(stall as *const () as u32);
        }
        write_volatile(VTOR, scratch as u32);
        asm!("dsb sy", "isb sy", options(nostack));
        (mask, old)
    };
    let result = operation();
    // SAFETY: Only bounded QSPI calls use this helper. A stall cannot return
    // and every normal return has restored XIP before re-enabling exceptions.
    unsafe {
        write_volatile(VTOR, old);
        asm!("dsb sy", "isb sy", "msr PRIMASK, {mask}", mask=in(reg) mask, options(nostack));
    }
    result
}

pub(super) struct Flash(QspiFlash);

impl Flash {
    #[cfg(feature = "ble-ab-ota")]
    pub(super) fn claim() -> Result<Self, u32> {
        // SAFETY: The debugger command arms an exclusive session after startup.
        // No DMA or competing Flash owner is present in this firmware.
        with_sram_vectors(|| unsafe { QspiFlash::claim(stall) })
            .map(Self)
            .map_err(|_| 42)
    }

    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    pub(super) fn check_idle_protection(&mut self) -> Result<(), Error> {
        with_sram_vectors(|| self.0.ready()).map_err(map_flash)
    }

    #[cfg(feature = "ble-ota-unit-start")]
    pub(super) fn read_factory_trim(&mut self, out: &mut [u8; fr8029dp_chip::radio::TRIM_BYTES]) {
        with_sram_vectors(|| self.0.read_factory_trim(out));
    }

    #[cfg(feature = "ab-supervisor")]
    pub(super) fn recover_at_reset() -> Result<Self, Error> {
        // SAFETY: The supervisor owns QSPI, including idle recovery after reset.
        with_sram_vectors(|| unsafe { QspiFlash::recover_idle_protection(stall) })
            .map(Self)
            .map_err(map_flash)
    }
}

fn map_flash(error: qspi::Error) -> Error {
    match error {
        qspi::Error::Bounds => Error::Invalid,
        qspi::Error::Profile | qspi::Error::Protection => Error::Media,
    }
}

impl Medium for Flash {
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Error> {
        with_sram_vectors(|| self.0.read(offset, out)).map_err(map_flash)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        with_sram_vectors(|| self.0.erase_sector(offset)).map_err(map_flash)
    }

    fn program(&mut self, offset: u32, value: &[u8]) -> Result<(), Error> {
        with_sram_vectors(|| self.0.program(offset, value)).map_err(map_flash)
    }
}
