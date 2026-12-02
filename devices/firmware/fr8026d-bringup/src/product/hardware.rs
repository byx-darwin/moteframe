//! NOR-backed receiver and board supervisor. Product code calls maintenance
//! admission only after its local self-tests and before starting other bus owners.
use super::*;
use core::{convert::Infallible, ptr::read_volatile};
use fr8026d_chip::qspi::{
    P25Q80, PartitionFlash,
    ota::{self, BoardPolicy, BootStore, Geometry, JournalFlash, JournalStore, Receiver, Staging},
};

#[repr(align(512))]
struct FaultTable([u32; 67]);
static mut FAULT_TABLE: FaultTable = FaultTable([0; 67]);

#[unsafe(link_section = ".ramfunc.fr26_product_stall")]
#[inline(never)]
extern "C" fn stall() -> ! {
    // SAFETY: Remain permanently in powered SRAM with IRQs masked after uncertain NOR status.
    unsafe {
        core::arch::asm!("cpsid i", "2:", "b 2b", options(noreturn, nostack));
    }
}

unsafe fn prepare_vectors() -> Result<u32, Error> {
    // SAFETY: The startup caller owns the dedicated table throughout initialization.
    let addr = unsafe { (&raw mut FAULT_TABLE.0).cast::<u32>() };
    let start = addr as u32;
    if !POWERED_SRAM.contains(&start)
        || start
            .checked_add(67 * 4)
            .is_none_or(|end| end > POWERED_SRAM.end)
        || !POWERED_SRAM.contains(&(stall as *const () as u32))
    {
        return Err(Error::Invalid);
    }
    // SAFETY: Caller exclusively initializes this powered, aligned table before bus or radio activity.
    unsafe {
        addr.write(APP_STACK.end);
        for i in 1..67 {
            addr.add(i).write(stall as *const () as u32);
        }
        core::arch::asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
    }
    Ok(start)
}

unsafe fn read_approvals() -> Result<Approvals, Error> {
    let mut record = [0; RECORD_BYTES];
    for (i, b) in record.iter_mut().enumerate() {
        // SAFETY: The caller supplies idle mapped P25Q80, and the build validated this dedicated region.
        *b = unsafe { read_volatile((XIP + MANIFEST_AREA.start + i as u32) as *const u8) };
    }
    Approvals::decode(&record)
}
unsafe fn verify_xip(image: Image) -> Result<(), Error> {
    let size =
        u32::from_le_bytes(image.manifest[..4].try_into().map_err(|_| Error::Invalid)?) as usize;
    if size > (image.area.range().end - image.area.range().start) as usize {
        return Err(Error::Invalid);
    }
    // SAFETY: The board supplies an exclusive coherent NOR; the approved descriptor is bounded to its slot.
    let raw =
        unsafe { core::slice::from_raw_parts((XIP + image.area.range().start) as *const u8, size) };
    boot_map()?.verify(image, raw).map(|_| ())
}

fn journal(bus: &P25Q80) -> Result<JournalStore<JournalFlash<'_>>, Error> {
    let ranges = sectors()?;
    // SAFETY: Both build-validated journal sectors are separately granted to this one logical owner.
    let views = unsafe { [bus.partition(ranges[0]), bus.partition(ranges[1])] };
    JournalStore::new(JournalFlash(views), slots()?, ranges)
}

/// Drive the board's actual SRAM0 supervisor from the current durable boot state.
///
/// # Safety
/// Enter once at privileged reset in the correct security state, with this
/// entire supervisor, its fault vectors, stack and both QSPI command sections
/// loaded into powered SRAM0. Product map, provisioned immutable approvals,
/// flash identity, cache state, DMA exclusion and watchdog reset route must be qualified.
pub unsafe fn supervise() -> Result<Infallible, Error> {
    if POWERED_SRAM.start > 0x2000_2000 || POWERED_SRAM.end < 0x2000_8000 {
        return Err(Error::Invalid);
    }
    // SAFETY: The board enters this complete image in owned SRAM0 with IRQs disabled.
    let bus = unsafe { P25Q80::recover_at_boot(stall) }.map_err(|_| Error::Media)?;
    // SAFETY: Boot recovery returned with idle, locked and coherent P25Q80.
    let approved = unsafe { read_approvals() }?;
    let mut store = journal(&bus)?;
    // SAFETY: The qualified supervisor owns QSPI, clocks and startup throughout CPU handoff.
    unsafe {
        ota::boot_verified(&mut store, &boot_map()?, |image| {
            approved.index(image).map(|_| ())
        })
    }
}

/// Board-owned controller and the independently verified running/fallback image.
pub struct Maintenance {
    bus: P25Q80,
    approved: Approvals,
    running: usize,
}

/// Claim the XIP-safe board backend. A separately resident maintenance image
/// can only admit OTA against a stable, approved, digest-verified fallback.
///
/// # Safety
/// Call only once, in privileged Thread mode, after product self-tests with VTOR
/// still identifying this image. Initialize all SRAM command sections and power
/// the configured SRAM. Exclude DMA/debugger NOR access for the bus lifetime,
/// qualify NOR/clock/PMU/reset and reserve real bounded windows for every OTA step.
/// The approval sector must be authenticated/protected independently of both apps.
pub unsafe fn claim_maintenance() -> Result<Maintenance, Error> {
    // SAFETY: The caller owns initialized exception routing, powered SRAM and QSPI.
    let vectors = unsafe { prepare_vectors() }?;
    // SAFETY: The hardware handle switches to validated SRAM vectors for the full duration of each command.
    let bus =
        unsafe { P25Q80::claim_xip(stall, POWERED_SRAM, vectors) }.map_err(|_| Error::Media)?;
    // SAFETY: Board supplies immutable factory policy and the real current VTOR.
    let (approved, vtor) = unsafe { (read_approvals()?, read_volatile(0xe000_ed08 as *const u32)) };
    let mut store = journal(&bus)?;
    let (running, trial) = approved.running(vtor, store.load()?)?;
    let image = approved.0[running];
    if trial {
        // SAFETY: Local self-tests succeeded, VTOR and journal both identify this actual running trial.
        unsafe { ota::confirm_running(&mut store, &boot_map()?, image, vectors) }?;
    } else {
        // SAFETY: Independent maintenance checks the stable application before allowing staging.
        unsafe { verify_xip(image) }?;
        if vtor == XIP + image.area.range().start {
            // SAFETY: A reset or lost acknowledgement can leave a durable confirmed entry and an armed watchdog.
            if !unsafe { fr8026d_chip::boot_watchdog::disarm() } {
                return Err(Error::Media);
            }
        }
    }
    Ok(Maintenance {
        bus,
        approved,
        running,
    })
}

/// P25Q80/board worst-case work estimates, supplied in the product map.
pub struct Timing;
impl Geometry for Timing {
    const ERASE_BYTES: u32 = 4096;
    const CHECKPOINT_BYTES: u32 = 4096;
    const ERASE_US: u32 = super::ERASE_US;
    const PROGRAM_US: u32 = super::PROGRAM_US;
}
/// Pinned image and physical two-sector commit policy used by the real receiver.
pub struct Policy<'a> {
    journal: JournalStore<JournalFlash<'a>>,
    approved: Approvals,
}
impl BootStore for Policy<'_> {
    fn load(&mut self) -> Result<BootState, Error> {
        self.journal.load()
    }
    fn replace(&mut self, before: BootState, next: BootState) -> Result<(), Error> {
        self.journal.replace(before, next)
    }
}
impl BoardPolicy for Policy<'_> {
    type Geometry = Timing;
    const SCAN_US: u32 = super::SCAN_US;
    const JOURNAL_US: u32 = super::JOURNAL_US;
    fn first_page(&self, image: Image, page: &[u8; 256]) -> Result<(), Error> {
        self.approved.index(image)?;
        boot_map()?.vectors(image, page).map(|_| ())
    }
}
/// Receiver for the active board's verified inactive slot and journal.
pub type ProductReceiver<'a, const RETRY: usize> =
    Receiver<PartitionFlash<'a>, Staging<Policy<'a>>, 256, RETRY>;

/// Construct the sole receiver for the current session. Retain it across BLE reconnects.
///
/// # Safety
/// Create one receiver only. The caller supplies fresh encrypted/authenticated peer
/// authorization and qualified work-window budgets for every command and pending poll.
pub unsafe fn receiver<const RETRY: usize>(
    board: &Maintenance,
) -> Result<ProductReceiver<'_, RETRY>, Error> {
    let running = board.approved.0[board.running];
    let target = board.approved.0[1 - board.running];
    // SAFETY: Caller grants only the inactive application region to a single receiver.
    let media = unsafe { board.bus.partition(target.area) };
    let policy = Policy {
        journal: journal(&board.bus)?,
        approved: board.approved,
    };
    Ok(Receiver::with_policy(
        media,
        Staging::new(policy, running.area, target.area)?,
        target.manifest,
    ))
}
