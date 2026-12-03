//! Hardware access runs with code, data, vectors and fault recovery in SRAM.
use super::{Error, Partition, SECTOR};
use crate::flash;
use core::{
    arch::asm,
    cell::RefCell,
    ops::Range,
    ptr::{read_volatile, write_volatile},
};
use fr802x_common::qspi::{self, QspiFlash};

const SRAM0_START: usize = 0x2000_0000;
const SRAM0_END: usize = 0x2000_8000;

impl From<qspi::Error> for Error {
    fn from(error: qspi::Error) -> Self {
        match error {
            qspi::Error::Bounds => Self::Bounds,
            qspi::Error::Profile => Self::Profile,
            qspi::Error::Protection => Self::Protection,
        }
    }
}

/// Sole controller owner. Partition handles borrow this value and serialize
/// each command through a single bus, even when a journal and image share it.
#[derive(Debug)]
pub struct P25Q80 {
    flash: RefCell<QspiFlash>,
    powered: Range<usize>,
    vectors: Option<u32>,
}

/// A board-approved window on the shared QSPI0 owner.
#[derive(Debug)]
pub struct PartitionFlash<'a> {
    bus: &'a P25Q80,
    area: Partition,
}

impl P25Q80 {
    /// Claim the locked, idle part. The board's linker/loader must put the complete
    /// `.ramfunc.qspi_slots` code and literals in powered executable SRAM0.
    ///
    /// # Safety
    /// Execute wholly from SRAM, including every exception path, data, stall routine
    /// and stack. Maintain exclusive QSPI/cache access, including DMA, debugger
    /// and other bus masters, throughout *all* uses. Confirm the 1 MiB P25Q80
    /// wiring, voltage, timing and controller profile. Volatile block protection
    /// is briefly removed across the die.
    /// The SRAM-only stall handler must stop or safely recover the board without
    /// touching XIP. Qualify execution windows and watchdog timing on the board.
    ///
    /// # Errors
    /// Rejects an unsuitable controller, memory, protection or SRAM configuration.
    pub unsafe fn claim(stall: extern "C" fn() -> !) -> Result<Self, Error> {
        // SAFETY: The caller supplied the exclusive SRAM execution window.
        unsafe { Self::open(stall, false) }
    }

    /// At startup restore the locked baseline after interruption. An idle,
    /// recognized unlocked state, including a stale WEL, can be repaired.
    /// Failed/unknown status requires board recovery before executing from Flash.
    ///
    /// # Safety
    /// Fulfil all requirements of [`Self::claim`]; no earlier operation or other
    /// owner may still be using the controller or WEL latch.
    ///
    /// # Errors
    /// Rejects unknown hardware, busy/indeterminate state or failed lock readback.
    pub unsafe fn recover_at_boot(stall: extern "C" fn() -> !) -> Result<Self, Error> {
        // SAFETY: The caller owns startup and the exclusive recovery window.
        unsafe { Self::open(stall, true) }
    }

    unsafe fn open(stall: extern "C" fn() -> !, recover: bool) -> Result<Self, Error> {
        let sram = SRAM0_START..SRAM0_END;
        if !sram.contains(&(stall as usize)) || !sram.contains(&qspi::command_address()) {
            return Err(Error::Profile);
        }
        // SAFETY: The caller owns powered, wired QSPI0 and excludes every XIP reader.
        let id = unsafe { flash::read_jedec_id() }.map_err(|_| Error::Profile)?;
        if id != [0x85, 0x60, 0x14] {
            return Err(Error::Profile);
        }
        // SAFETY: The positive probe and board contract cover SRAM, ownership,
        // ordinary command mode, cache and fault routing for the shared engine.
        let flash = unsafe {
            if recover {
                QspiFlash::recover_idle_protection(stall)
            } else {
                QspiFlash::claim(stall)
            }
        }?;
        Ok(Self {
            flash: RefCell::new(flash),
            powered: sram,
            vectors: None,
        })
    }

    /// Claim a P25Q80 from a privileged XIP maintenance/application image. Each
    /// sensitive transfer uses SRAM commands and temporary SRAM fault vectors.
    ///
    /// # Safety
    /// The board runs on the FR8026D, powers the entire specified SRAM interval,
    /// initializes the 512-aligned fault table and its handlers, copies both
    /// QSPI command sections and their literals into SRAM, and owns all QSPI,
    /// cache, DMA and debugger accesses. Fault handlers must stay wholly in
    /// powered SRAM. The stall handler must never return. All participating
    /// threads use powered stacks and maintain the same clock/pad configuration.
    ///
    /// # Errors
    /// Rejects a bad SRAM range, exception table, controller, identity or protection profile.
    pub unsafe fn claim_xip(
        stall: extern "C" fn() -> !,
        powered: Range<u32>,
        vectors: u32,
    ) -> Result<Self, Error> {
        let ram = powered.start as usize..powered.end as usize;
        let stig = crate::flash::xip::command_range();
        if stig.start < ram.start
            || stig.end > ram.end
            || stig.is_empty()
            || ram.start < SRAM0_START
            || ram.end > 0x2001_8000
            || ram.is_empty()
            || !vectors.is_multiple_of(512)
            || !ram.contains(&(vectors as usize))
            || (vectors as usize)
                .checked_add(67 * 4)
                .is_none_or(|end| end > ram.end)
            || !ram.contains(&(stall as usize))
            || !ram.contains(&qspi::command_address())
            || qspi::command_end() > ram.end
            || qspi::command_end() <= qspi::command_address()
        {
            return Err(Error::Profile);
        }
        let sp: usize;
        let ipsr: u32;
        let control: u32;
        // SAFETY: Read-only special register inspection.
        unsafe {
            asm!("mov {}, sp","mrs {}, IPSR","mrs {}, CONTROL",out(reg) sp,out(reg) ipsr,out(reg) control,options(nomem,nostack,preserves_flags));
        }
        if ipsr != 0 || control & 1 != 0 || sp < ram.start + 64 || sp > ram.end {
            return Err(Error::Profile);
        }
        for offset in [8, 12] {
            // SAFETY: The checked table is initialized and powered by the board.
            let handler = unsafe { read_volatile((vectors + offset) as *const u32) };
            if handler & 1 == 0 || !ram.contains(&((handler & !1) as usize)) {
                return Err(Error::Profile);
            }
        }
        let flash = with_vectors(Some(vectors), || {
            // SAFETY: The entire STIG read and its timeout path run in powered SRAM.
            let id = unsafe { flash::read_jedec_id_xip(stall) }.map_err(|_| Error::Profile)?;
            if id != [0x85, 0x60, 0x14] {
                return Err(Error::Profile);
            }
            // SAFETY: QSPI is idle between SRAM commands; the board excludes all other clients.
            unsafe { QspiFlash::claim(stall) }.map_err(Into::into)
        })?;
        Ok(Self {
            flash: RefCell::new(flash),
            powered: ram,
            vectors: Some(vectors),
        })
    }

    /// Grant access to a validated partition on this controller.
    ///
    /// # Safety
    /// The board owns the specified bytes. Validate the grant against the
    /// actual installed boot/application/calibration layout and serialize any
    /// logical overlap with other users for the lifetime of the handle.
    pub unsafe fn partition(&self, area: Partition) -> PartitionFlash<'_> {
        PartitionFlash { bus: self, area }
    }
}

impl PartitionFlash<'_> {
    /// Physical range available to this handle.
    #[must_use]
    pub const fn partition(&self) -> Partition {
        self.area
    }

    /// Read bytes from this partition.
    ///
    /// # Errors
    /// Rejects a span extending beyond the grant.
    pub fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.area.check_read(offset, bytes.len())?;
        self.bus
            .flash
            .borrow_mut()
            .read(offset, bytes)
            .map_err(Into::into)
    }

    /// Erase and verify one sector, returning with global protection restored.
    ///
    /// # Errors
    /// Rejects invalid geometry, protection or erased-byte readback.
    pub fn erase_sector(&mut self, offset: u32) -> Result<(), Error> {
        self.area.check_erase(offset)?;
        self.erase_checked(offset)
    }

    fn erase_checked(&mut self, offset: u32) -> Result<(), Error> {
        let mut flash = self.bus.flash.borrow_mut();
        with_vectors(self.bus.vectors, || flash.erase_sector(offset))?;
        let mut chunk = [0; 32];
        for i in (0..SECTOR as u32).step_by(chunk.len()) {
            flash.read(offset + i, &mut chunk)?;
            if chunk != [0xff; 32] {
                return Err(Error::Verify);
            }
        }
        Ok(())
    }

    /// Program and verify at most one page from board-qualified powered SRAM.
    ///
    /// # Errors
    /// Rejects an invalid span, protection status or data readback.
    pub fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.check_program(offset, bytes)?;
        self.program_checked(offset, bytes)
    }

    fn check_program(&self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.area.check_program(offset, bytes.len())?;
        let source = bytes.as_ptr() as usize;
        if source < self.bus.powered.start
            || source
                .checked_add(bytes.len())
                .is_none_or(|end| end > self.bus.powered.end)
        {
            return Err(Error::Bounds);
        }
        Ok(())
    }

    fn program_checked(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        let mut flash = self.bus.flash.borrow_mut();
        with_vectors(self.bus.vectors, || flash.program(offset, bytes))?;
        let mut check = [0; 32];
        for (i, expected) in bytes.chunks(32).enumerate() {
            let observed = &mut check[..expected.len()];
            flash.read(offset + (i * 32) as u32, observed)?;
            if observed != expected {
                return Err(Error::Verify);
            }
        }
        Ok(())
    }
}

// Only private handles validated at claim can supply a table. RAM-only owners
// already guarantee SRAM vectors. The callback never unwinds or returns with
// an outstanding Flash command; ambiguous timeouts take the SRAM stall exit.
fn with_vectors<T>(vectors: Option<u32>, run: impl FnOnce() -> T) -> T {
    let Some(table) = vectors else {
        return run();
    };
    let vtor = 0xe000_ed08 as *mut u32;
    let (mask, previous): (u32, u32);
    // SAFETY: claim validated the temporary VTOR; caller owns interrupt routing through return.
    unsafe {
        asm!("mrs {}, PRIMASK","cpsid i",out(reg) mask,options(nostack,preserves_flags));
        previous = read_volatile(vtor);
        write_volatile(vtor, table);
        asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
    }
    let result = run();
    // SAFETY: Every hardware command restored idle XIP or took a nonreturning SRAM exit.
    unsafe {
        write_volatile(vtor, previous);
        asm!("dsb sy","isb sy","msr PRIMASK, {}",in(reg) mask,options(nostack,preserves_flags));
    }
    result
}

/// Exclusive access to an authorized, byte-readable XIP area. The controller owner remains
/// mutably borrowed, excluding competing partition handles while any mapped bytes are live.
#[derive(Debug)]
pub struct MappedPartition<'a> {
    partition: PartitionFlash<'a>,
    readable: bool,
}
impl P25Q80 {
    /// Lend the controller exclusively for a checked partition until the returned handle drops.
    ///
    /// # Safety
    /// Meet the controller claim requirements, including SRAM command and vector residency.
    /// Validate the board's physical ownership map. The XIP window must support coherent
    /// normal-memory byte/slice reads, remain powered, and have no unaccounted writers or
    /// cache aliases, including DMA, interrupts and debugger access, for the entire borrow.
    ///
    /// # Errors
    /// Requires an idle controller and the expected device protection state.
    pub unsafe fn mapped_partition(
        &mut self,
        area: Partition,
    ) -> Result<MappedPartition<'_>, Error> {
        with_vectors(self.vectors, || self.flash.get_mut().ready())?;
        Ok(MappedPartition {
            partition: PartitionFlash { bus: self, area },
            readable: true,
        })
    }
}
impl MappedPartition<'_> {
    /// Authorized physical offset range.
    #[must_use]
    pub const fn partition(&self) -> Partition {
        self.partition.area
    }

    /// Borrow stable bytes until the next exclusive operation.
    /// # Errors
    /// Rejects an out-of-partition span and uncertain prior mutations.
    pub fn view(&self, offset: u32, len: usize) -> Result<&[u8], Error> {
        if !self.readable {
            return Err(Error::Protection);
        }
        let span = self.partition.area.mapped_range(offset, len)?;
        // SAFETY: exclusive controller borrow and the constructor's coherence requirements
        // keep these initialized, readable NOR bytes stable for the returned borrow.
        Ok(unsafe { core::slice::from_raw_parts(span.start as *const u8, len) })
    }

    /// Erase and verify one physical sector, with no simultaneous mapped reader.
    /// # Errors
    /// Report an invalid erase range without changing the handle. Invalidate the
    /// handle if the erase or readback fails after validation.
    pub fn erase_sector(&mut self, offset: u32) -> Result<(), Error> {
        if !self.readable {
            return Err(Error::Protection);
        }
        self.partition.area.check_erase(offset)?;
        self.readable = false;
        self.partition.erase_checked(offset)?;
        self.readable = true;
        Ok(())
    }

    /// Program and verify one page-bounded span from powered SRAM.
    /// # Errors
    /// Report an invalid range or SRAM source without changing the handle.
    /// Invalidate the handle if the program or readback fails after validation.
    pub fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        if !self.readable {
            return Err(Error::Protection);
        }
        self.partition.check_program(offset, bytes)?;
        self.readable = false;
        self.partition.program_checked(offset, bytes)?;
        self.readable = true;
        Ok(())
    }
}
