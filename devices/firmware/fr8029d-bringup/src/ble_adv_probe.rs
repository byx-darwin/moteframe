use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
    ptr::{read_volatile, write_volatile},
};
#[cfg(not(any(
    feature = "fr8026d-radio",
    feature = "boot-slot-a",
    feature = "boot-slot-b"
)))]
use fr8029d_bringup::XIP_ENTRY;
use fr8029d_bringup::advertising::{CLOCK_MASK, status_slot};
#[cfg(all(feature = "ble-connect-probe", not(feature = "ble-gatt-board")))]
use fr8029d_bringup::advertising::{CONNECTABLE_ADDRESS, CONNECTABLE_DATA, connectable_control};
#[cfg(not(feature = "ble-gatt-board"))]
use fr8029d_bringup::advertising::{
    CONTROL_OFFSET, TX_PAYLOAD_OFFSET, advance_clock, advertising_slot, slot_complete,
};
#[cfg(not(feature = "ble-connect-probe"))]
use fr8029d_bringup::advertising::{TX_OFFSET, advertising_control, tx_descriptor};

#[cfg(feature = "boot-slot-a")]
const BOARD_XIP_ENTRY: u32 = fr8029d_bringup::boot_policy::Slot::A.xip_address();
#[cfg(feature = "boot-slot-b")]
const BOARD_XIP_ENTRY: u32 = fr8029d_bringup::boot_policy::Slot::B.xip_address();
#[cfg(all(
    feature = "ble-gatt-board",
    not(feature = "fr8026d-radio"),
    not(any(feature = "boot-slot-a", feature = "boot-slot-b"))
))]
const BOARD_XIP_ENTRY: u32 = XIP_ENTRY;

#[cfg(any(
    all(feature = "ble-connect-probe", not(feature = "ble-gatt-xip")),
    feature = "ble-gatt-xip-compact"
))]
global_asm!(
    include_str!("../../../runtimes/cortex-m/compact_memory.s"),
    options(raw)
);

global_asm!(
    ".set __fr26_sram_takeover, {fr26}",
    ".set __fr29_use_freertos, {freertos}",
    ".set __fr29_use_event_wake, {event_wake}",
    include_str!("startup.s"),
    fr26 = const cfg!(feature = "fr8026d-radio") as u8,
    freertos = const cfg!(feature = "ble-gatt-freertos") as u8,
    event_wake = const cfg!(all(feature = "ble-gatt-board", feature = "ble-gatt-event-driven")) as u8,
);

#[cfg(feature = "fr8026d-maintenance")]
mod fr26_maintenance;
mod radio_hardware;
#[cfg(feature = "fr8026d-radio")]
use fr8026d_chip::radio::PACKET_RAM;
#[cfg(not(feature = "fr8026d-radio"))]
use fr8029d_chip::radio::PACKET_RAM;
use radio_hardware::{clock, write_record};

#[cfg(feature = "ble-connect-probe")]
mod connect_probe;
#[cfg(feature = "ble-connect-probe")]
mod connect_radio;
#[cfg(feature = "ble-gatt-board")]
mod gatt_board_radio;
#[cfg(feature = "ble-gatt-board")]
mod gatt_board_time;
#[cfg(all(feature = "ble-gatt-board", feature = "ble-gatt-event-driven"))]
mod gatt_board_wake;

#[cfg(all(feature = "ble-gatt-event-driven", feature = "ble-gatt-board"))]
fn write8(address: usize, value: u8) {
    // SAFETY: The board wake code uses this for local NVIC priorities.
    unsafe { write_volatile(address as *mut u8, value) };
}

#[cfg(not(feature = "ble-gatt-board"))]
const BASEBAND_ID: usize = 0x4000_0004;
#[cfg(not(feature = "ble-gatt-board"))]
const IRQ_MASK: usize = 0x4000_0018;
#[cfg(not(feature = "ble-gatt-board"))]
use fr8029d_chip::radio::IRQ_EVENT_END;
#[cfg(not(feature = "ble-adv-cold"))]
const EVENT_LIMIT: u32 = 460;
#[cfg(not(feature = "ble-adv-cold"))]
const SLOT_LEAD_TICKS: u32 = 2;
#[cfg(feature = "ble-adv-cold")]
const SLOT_LEAD_TICKS: u32 = 12;
#[cfg(all(feature = "ble-adv-cold", not(feature = "ble-gatt-board")))]
const EVENT_LIMIT: u32 = 2500;
#[cfg(all(
    feature = "ble-adv-cold",
    not(any(feature = "ble-adv-cold-xip", feature = "ble-connect-probe"))
))]
const COLD_DATA: &[u8; 15] = b"\x02\x01\x06\x0b\x09FR29-CLD03";
#[cfg(all(feature = "ble-adv-cold-xip", not(feature = "ble-connect-probe")))]
const COLD_DATA: &[u8; 15] = b"\x02\x01\x06\x0b\x09FR29-BOOT1";

unsafe extern "C" {
    static mut __diagnostics_start: [u32; 64];
    #[cfg(feature = "ble-gatt-board")]
    static __stack_bottom: u8;
    #[cfg(all(feature = "fr8026d-radio", feature = "ble-gatt-freertos"))]
    static __fr26_boot_stack_bottom: u8;
    #[cfg(feature = "ble-gatt-freertos")]
    fn fr29_freertos_start(entry: extern "C" fn(*mut core::ffi::c_void));
}

#[cfg(any(
    not(feature = "ble-gatt-board"),
    all(feature = "ble-gatt-event-driven", not(feature = "ble-gatt-freertos"))
))]
fn read32(address: usize) -> u32 {
    // SAFETY: Call sites use word-aligned registers mapped on the pinned board.
    unsafe { read_volatile(address as *const u32) }
}

#[cfg(all(feature = "ble-gatt-board", feature = "ble-gatt-event-driven"))]
fn write32(address: usize, value: u32) {
    // SAFETY: Call sites use the board interrupt and wake timer registers.
    unsafe { write_volatile(address as *mut u32, value) };
}

fn diagnostic(index: usize, value: u32) {
    #[cfg(all(
        feature = "ble-gatt-board",
        any(feature = "logging", feature = "diagnostics")
    ))]
    if index == 2 && value != 0 {
        moteframe_services::BOOT.fail(value);
    }
    // SAFETY: The linker reserves 64 words. All producers use constant bounded indices.
    unsafe {
        write_volatile(
            (&raw mut __diagnostics_start).cast::<u32>().add(index),
            value,
        );
    }
}

#[cfg(feature = "ble-connect-probe")]
// Share the saturating counter update across IRQ and foreground trace sites.
#[cfg_attr(
    all(feature = "ble-gatt-freertos", not(feature = "ble-gatt-xip")),
    inline(never)
)]
fn increment(index: usize) {
    // SAFETY: Each trace index has one producer on this core. IRQ counters
    // use separate indices from the foreground counters.
    let previous =
        unsafe { read_volatile((&raw const __diagnostics_start).cast::<u32>().add(index)) };
    diagnostic(index, previous.saturating_add(1));
}

#[cfg(not(feature = "ble-gatt-board"))]
fn delay_ticks(ticks: u32) -> Option<u32> {
    let start = clock()?;
    for _ in 0..2_000_000 {
        let now = clock()?;
        if now.wrapping_sub(start) & CLOCK_MASK >= ticks {
            return Some(now);
        }
    }
    None
}

#[cfg(not(feature = "ble-gatt-board"))]
fn exchange_slot(index: u32) -> usize {
    PACKET_RAM + index as usize * fr8029d_chip::radio::SLOT_STRIDE
}

#[cfg(not(feature = "ble-gatt-board"))]
fn wait_event(index: u32) -> Result<(), u32> {
    for _ in 0..300_000 {
        #[cfg(feature = "ble-adv-cold")]
        if let Some(error) = radio_hardware::scheduler_fault() {
            diagnostic(15, error);
            return Err(15);
        }
        let Some(status) = radio_hardware::take_event_end() else {
            continue;
        };
        diagnostic(6, status);
        if status & 2 == 0 || status_slot(status) != index {
            continue;
        }
        let flags = radio_hardware::packet_halfword(exchange_slot(index));
        diagnostic(7, u32::from(flags));
        return if slot_complete(flags) { Ok(()) } else { Err(5) };
    }
    Err(4)
}

#[cfg(not(feature = "ble-gatt-board"))]
fn advertise(boot_vtor: u32) -> Result<(), u32> {
    if boot_vtor != XIP_ENTRY {
        return Err(2);
    }
    #[cfg(feature = "ble-adv-cold")]
    radio_hardware::initialize()?;

    if read32(BASEBAND_ID) != 0x1949_1001 || read32(IRQ_MASK) & IRQ_EVENT_END == 0 {
        return Err(2);
    }
    // Let the previous firmware's final event finish with the CPU scheduler stopped.
    let start = delay_ticks(64).ok_or(3_u32)?;
    diagnostic(5, start);
    #[cfg(feature = "ble-adv-cold")]
    let mut index = 0;
    #[cfg(not(feature = "ble-adv-cold"))]
    let mut index = (radio_hardware::pending_slot() + 1) & 15;
    radio_hardware::clear_completed_event();
    #[cfg(feature = "ble-connect-probe")]
    let (control, adv_data) = (
        connectable_control(CONNECTABLE_ADDRESS),
        CONNECTABLE_DATA.as_slice(),
    );
    #[cfg(all(feature = "ble-adv-cold", not(feature = "ble-connect-probe")))]
    let (control, adv_data) = (advertising_control(), COLD_DATA.as_slice());
    #[cfg(not(feature = "ble-adv-cold"))]
    let (control, adv_data) = (
        advertising_control(),
        fr8029d_bringup::advertising::ADV_DATA.as_slice(),
    );
    write_record(PACKET_RAM + usize::from(CONTROL_OFFSET), &control);
    let payload_address = PACKET_RAM + usize::from(TX_PAYLOAD_OFFSET);
    for (index, &byte) in adv_data.iter().enumerate() {
        radio_hardware::set_packet_byte(payload_address + index, byte);
    }
    #[cfg(feature = "ble-connect-probe")]
    let mut receiver = connect_probe::Receiver::start();

    let mut jitter = start.wrapping_add(1);
    for count in 0..EVENT_LIMIT {
        #[cfg(not(feature = "ble-connect-probe"))]
        write_record(PACKET_RAM + usize::from(TX_OFFSET), &tx_descriptor());
        let now = clock().ok_or(3_u32)?;
        write_record(
            exchange_slot(index),
            &advertising_slot(advance_clock(now, SLOT_LEAD_TICKS)),
        );
        diagnostic(10, read32(0x4000_0120));
        diagnostic(11, read32(0x4000_0140));
        diagnostic(12, read32(0x4000_0144));
        diagnostic(13, read32(0x4000_0150));
        diagnostic(14, read32(0x4000_0000));
        radio_hardware::arm_slot(index);
        diagnostic(2, 1);
        diagnostic(3, count + 1);
        diagnostic(8, index);
        let result = wait_event(index);
        #[cfg(feature = "ble-connect-probe")]
        if matches!(result, Ok(()) | Err(5))
            && let Some((request, time)) = receiver.drain(CONNECTABLE_ADDRESS)?
        {
            return connect_radio::probe_link(&mut receiver, request, time, (index + 1) & 15);
        }
        result?;
        diagnostic(4, count + 1);
        index = (index + 1) & 15;
        jitter = jitter.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        delay_ticks(320 + ((jitter >> 24) % 33)).ok_or(3_u32)?;
    }
    Ok(())
}

#[unsafe(no_mangle)]
extern "C" fn fr8029d_probe_main(boot_vtor: u32) -> ! {
    let words = if cfg!(feature = "ble-gatt-board") {
        64
    } else if cfg!(feature = "ble-connect-probe") {
        40
    } else {
        16
    };
    for index in 0..words {
        diagnostic(index, 0);
    }
    diagnostic(1, 1);
    diagnostic(9, boot_vtor);
    diagnostic(0, u32::from_le_bytes(*b"FA1M"));
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.start();
    #[cfg(feature = "resources")]
    {
        use moteframe_services::resources::Map;
        const RADIO: u32 = 1;
        const TICK: u32 = 2;
        const REQUIRED: u32 = RADIO | TICK;
        static BOARD: Map = Map::new(0, REQUIRED);
        // The startup owner retains this entire route until reset.
        if BOARD.claim(0, REQUIRED).is_err() {
            #[cfg(all(
                not(feature = "ble-gatt-board"),
                any(feature = "logging", feature = "diagnostics")
            ))]
            moteframe_services::BOOT.fail(0x5253);
            diagnostic(2, 0x5253);
            park();
        }
    }
    #[cfg(feature = "ble-gatt-board")]
    {
        #[cfg(not(feature = "fr8026d-radio"))]
        if boot_vtor != BOARD_XIP_ENTRY {
            diagnostic(2, 2);
            park();
        }
        #[cfg(all(
            feature = "ble-gatt-xip",
            not(any(feature = "boot-slot-a", feature = "boot-slot-b"))
        ))]
        // SAFETY: Reset_Handler copied the QSPI routine to SRAM and masked
        // interrupts. No task, radio or other Flash owner has started yet.
        if !unsafe { fr8029d_chip::qspi::restore_boot_protection(protection_stall) } {
            diagnostic(2, 0x5052);
            park();
        }
        // FR26 cold calibration also uses the contiguous, still-unpublished task
        // stacks. Reset masked interrupts and selected privileged Thread mode on MSP.
        #[cfg(all(feature = "fr8026d-radio", feature = "ble-gatt-freertos"))]
        let startup_limit = &raw const __fr26_boot_stack_bottom;
        #[cfg(not(all(feature = "fr8026d-radio", feature = "ble-gatt-freertos")))]
        let startup_limit = &raw const __stack_bottom;
        // SAFETY: The linker reserves this entire range for startup.
        unsafe {
            asm!("msr MSPLIM, {limit}", limit = in(reg) startup_limit,
                 options(nostack, preserves_flags));
        }
        #[cfg(feature = "fr8026d-maintenance")]
        // SAFETY: Privileged reset masked IRQs. No radio, DMA or RTOS uses
        // QSPI. The grant, image identity and powered SRAM come from the board.
        let Ok(board) = (unsafe { fr8026d_bringup::product::hardware::claim_maintenance() }) else {
            diagnostic(2, 0x4f54);
            park();
        };
        #[cfg(feature = "fr8026d-radio")]
        {
            let result = radio_hardware::initialize();
            #[cfg(feature = "ble-gatt-freertos")]
            // SAFETY: Calibration has returned. Restore the full dedicated IRQ
            // stack guard before spawning tasks or enabling their interrupts.
            unsafe {
                asm!("msr MSPLIM, {limit}", limit = in(reg) &raw const __stack_bottom,
                     options(nostack, preserves_flags));
            }
            if let Err(error) = result {
                diagnostic(2, error);
                park();
            }
        }
        #[cfg(feature = "ble-gatt-freertos")]
        {
            #[cfg(feature = "fr8026d-maintenance")]
            // SAFETY: Reset executes once before task creation; the sole consumer
            // starts afterwards on its permanent BLE task stack.
            unsafe {
                (&raw mut MAINTENANCE_BOARD).write(core::mem::MaybeUninit::new(board));
            };
            // SAFETY: Called once on the startup MSP. The kernel owns the
            // static task stacks and passes its unused task parameter to Rust.
            unsafe { fr29_freertos_start(run_ble_task) };
            diagnostic(2, 3);
            park()
        }
        #[cfg(not(feature = "ble-gatt-freertos"))]
        run_gatt_foreground(
            #[cfg(feature = "fr8026d-maintenance")]
            &board,
        )
    }
    #[cfg(not(feature = "ble-gatt-board"))]
    run_advertisement_probe(boot_vtor)
}

#[cfg(feature = "ble-gatt-board")]
fn run_gatt_foreground(
    #[cfg(feature = "fr8026d-maintenance")] board: &fr8026d_bringup::product::hardware::Maintenance,
) -> ! {
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.ready();
    #[cfg(feature = "fr8026d-radio")]
    let radio = gatt_board_radio::Radio::after_cold_start();
    #[cfg(not(feature = "fr8026d-radio"))]
    let radio = gatt_board_radio::Radio::new();
    gatt_board_time::run(
        radio,
        #[cfg(feature = "fr8026d-maintenance")]
        board,
    )
}

// FreeRTOS reuses the startup MSP. Keep the unique board owner in static
// storage before starting the kernel; only the one BLE task accesses it.
#[cfg(all(feature = "fr8026d-maintenance", feature = "ble-gatt-freertos"))]
static mut MAINTENANCE_BOARD: core::mem::MaybeUninit<
    fr8026d_bringup::product::hardware::Maintenance,
> = core::mem::MaybeUninit::uninit();

#[cfg(feature = "ble-gatt-freertos")]
extern "C" fn run_ble_task(_parameter: *mut core::ffi::c_void) {
    #[cfg(feature = "fr8026d-maintenance")]
    // SAFETY: Reset published the board before starting this unique foreground
    // task. No other task, IRQ or subsequent startup invocation borrows it.
    let board = unsafe {
        &*(&raw const MAINTENANCE_BOARD).cast::<fr8026d_bringup::product::hardware::Maintenance>()
    };
    run_gatt_foreground(
        #[cfg(feature = "fr8026d-maintenance")]
        board,
    )
}

#[cfg(not(feature = "ble-gatt-board"))]
fn run_advertisement_probe(boot_vtor: u32) -> ! {
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.ready();
    let state = match advertise(boot_vtor) {
        Ok(()) => 6,
        Err(code) => {
            #[cfg(any(feature = "logging", feature = "diagnostics"))]
            moteframe_services::BOOT.fail(code);
            code
        }
    };
    diagnostic(2, state);
    park()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.fail(0xffff);
    park()
}

fn park() -> ! {
    loop {
        // SAFETY: WFI does not dereference memory or change the stack and waits with IRQs masked.
        unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
    }
}

#[cfg(all(feature = "qspi-config", not(feature = "mic1-config-layout-v1")))]
pub mod qspi_slots;

#[cfg(all(
    feature = "ble-gatt-xip",
    not(any(feature = "boot-slot-a", feature = "boot-slot-b"))
))]
#[unsafe(link_section = ".ramfunc.protection_stall")]
extern "C" fn protection_stall() -> ! {
    loop {
        core::hint::spin_loop();
    }
}
