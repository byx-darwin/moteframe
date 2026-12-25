//! SRAM-only startup and heartbeat with debugger-readable counters.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(all(target_os = "none", feature = "ble-gatt-client"))]
core::arch::global_asm!(
    include_str!("../../../runtimes/cortex-m/compact_memory.s"),
    options(raw)
);

#[cfg(not(target_os = "none"))]
fn main() {
    eprintln!("fr8029dp-heartbeat requires thumbv8m.main-none-eabi");
}

#[cfg(all(target_os = "none", psram_debug_probe))]
mod cycle_clock;

#[cfg(all(
    target_os = "none",
    any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual")
))]
fn startup_board_work() -> impl fr8029dp_bringup::board_work::BoardWork {
    use fr8029dp_bringup::board_work::{BoardWork, WorkWindow};

    struct ReferenceBoard;

    impl BoardWork for ReferenceBoard {
        fn step(&mut self, _window: WorkWindow<'_>) {}

        #[cfg(feature = "ble-ab-ota")]
        fn check_trial(&mut self) -> bool {
            // The reference probe only requires the CPU, clock, NOR and radio checks.
            true
        }
    }

    ReferenceBoard
}

#[cfg(target_os = "none")]
mod device {
    #[cfg(psram_debug_probe)]
    use crate::cycle_clock::{cycle_count, enable_cycle_clock};
    use core::{
        arch::{asm, global_asm},
        panic::PanicInfo,
        sync::atomic::{AtomicU32, Ordering::Relaxed},
    };
    use fr8029dp_bringup::{
        Startup,
        startup_status::{self, Phase},
    };

    const STACK_PATTERN: u32 = 0xa5a5_a5a5;
    global_asm!(
        include_str!(concat!(env!("OUT_DIR"), "/dp-app-startup.s")),
        options(raw),
    );

    #[unsafe(no_mangle)]
    static fr29dp_heartbeat: AtomicU32 = AtomicU32::new(0);
    #[unsafe(no_mangle)]
    static fr29dp_msp_free_bytes: AtomicU32 = AtomicU32::new(0);
    #[cfg(feature = "freertos")]
    #[unsafe(no_mangle)]
    static fr29dp_task_free_bytes: AtomicU32 = AtomicU32::new(0);
    #[cfg(feature = "freertos")]
    #[unsafe(no_mangle)]
    static fr29dp_idle_free_bytes: AtomicU32 = AtomicU32::new(0);
    #[cfg(psram_debug_probe)]
    #[unsafe(no_mangle)]
    static fr29dp_psram_command: AtomicU32 = AtomicU32::new(0);
    #[cfg(psram_debug_probe)]
    #[unsafe(no_mangle)]
    static fr29dp_psram_result: AtomicU32 = AtomicU32::new(0);
    #[cfg(psram_debug_probe)]
    #[unsafe(no_mangle)]
    static fr29dp_psram_fault: AtomicU32 = AtomicU32::new(0);
    #[cfg(psram_debug_probe)]
    #[unsafe(no_mangle)]
    static fr29dp_psram_gated_us: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" {
        static __stack_bottom: u32;
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_main() -> ! {
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.start();
        // SAFETY: These are aligned read-only observations of privileged CPU
        // and system clock registers on the selected FR802x target.
        let startup = unsafe {
            Startup {
                cpuid: (0xe000_ed00 as *const u32).read_volatile(),
                clock_select: (0xe005_3004 as *const u32).read_volatile(),
                clock_divide: (0xe005_3008 as *const u32).read_volatile(),
                initialized_word: startup_status::read(),
                zeroed_word: fr29dp_heartbeat.load(Relaxed),
            }
        };
        if let Err(error) = startup.verify() {
            fr29dp_fail(error as u32);
        }
        #[cfg(feature = "resources")]
        {
            use moteframe_services::resources::Map;
            const SYSTICK: u32 = 1;
            const PSRAM: u32 = 2;
            const RADIO: u32 = 4;
            const REQUIRED: u32 = SYSTICK | PSRAM | RADIO;
            let request = SYSTICK
                | (u32::from(cfg!(feature = "psram")) * PSRAM)
                | (u32::from(cfg!(any(
                    feature = "ble-scan",
                    feature = "ble-peripheral-radio"
                ))) * RADIO);
            static BOARD: Map = Map::new(0, REQUIRED);
            // The startup owner retains this entire route until reset.
            if BOARD.claim(0, request).is_err() {
                fr29dp_fail(0x10f);
            }
        }
        run_heartbeat()
    }

    #[cfg(not(feature = "freertos"))]
    fn run_heartbeat() -> ! {
        const CSR: *mut u32 = 0xe000_e010 as *mut u32;
        const RVR: *mut u32 = 0xe000_e014 as *mut u32;
        const CVR: *mut u32 = 0xe000_e018 as *mut u32;
        const COUNT_FLAG: u32 = 1 << 16;
        // SAFETY: This image alone owns SysTick. CPU clock validated at entry.
        // Select the CPU clock and enable counting without enabling its IRQ.
        unsafe {
            RVR.write_volatile(fr8029dp_bringup::CLOCK_HZ / 10 - 1);
            CVR.write_volatile(0);
            CSR.write_volatile(0x05);
        }
        startup_status::record(Phase::BareRunning);
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.ready();
        #[cfg(psram_debug_probe)]
        let mut service_psram = psram_command_service();
        #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
        let mut board_work = crate::startup_board_work();
        loop {
            // SAFETY: Read the owned SysTick status, which clears COUNTFLAG.
            if unsafe { CSR.read_volatile() } & COUNT_FLAG != 0 {
                heartbeat();
                #[cfg(psram_debug_probe)]
                service_psram();
                #[cfg(any(feature = "ble-scan", feature = "ble-peripheral-radio"))]
                service_radio(
                    #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
                    &mut board_work,
                );
            }
        }
    }

    #[cfg(feature = "freertos")]
    unsafe extern "C" {
        fn fr29dp_start_scheduler() -> !;
        fn fr29dp_stack_remaining(idle: bool) -> u32;
        fn vTaskDelay(ticks: u32);
    }

    #[cfg(feature = "freertos")]
    fn run_heartbeat() -> ! {
        startup_status::record(Phase::StartingScheduler);
        // SAFETY: This is the sole entry into the configured static scheduler.
        unsafe { fr29dp_start_scheduler() }
    }

    #[cfg(feature = "freertos")]
    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_heartbeat_task(_: *mut core::ffi::c_void) -> ! {
        startup_status::record(Phase::FreeRtosRunning);
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.ready();
        #[cfg(psram_debug_probe)]
        let mut service_psram = psram_command_service();
        #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
        let mut board_work = crate::startup_board_work();
        loop {
            // SAFETY: The heartbeat and Idle tasks now exist. Periodic delay
            // uses the configured 1 kHz, 32-bit kernel tick.
            unsafe {
                fr29dp_task_free_bytes.store(fr29dp_stack_remaining(false), Relaxed);
                fr29dp_idle_free_bytes.store(fr29dp_stack_remaining(true), Relaxed);
            }
            heartbeat();
            #[cfg(psram_debug_probe)]
            service_psram();
            #[cfg(any(feature = "ble-scan", feature = "ble-peripheral-radio"))]
            service_radio(
                #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
                &mut board_work,
            );
            // SAFETY: The kernel is active and the caller is its heartbeat task.
            unsafe { vTaskDelay(100) };
        }
    }

    #[cfg(any(feature = "ble-scan", feature = "ble-peripheral-radio"))]
    fn service_radio(
        #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
        board: &mut impl fr8029dp_bringup::board_work::BoardWork,
    ) {
        #[cfg(psram_debug_probe)]
        if fr29dp_psram_result.load(Relaxed) == 7 {
            // Finish measuring the gated interval before beginning the blocking RF probe.
            return;
        }
        // SAFETY: This firmware owns startup, the radio and optional OTA NOR.
        // Only the selected foreground or static heartbeat task enters it.
        unsafe {
            fr8029dp_bringup::radio_runtime::service(
                #[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
                board,
            );
        }
    }

    fn heartbeat() {
        let low = (&raw const __stack_bottom).addr();
        let primask: u32;
        let mut end: usize;
        // SAFETY: Prevent exception stack use while scanning only the area
        // below the live MSP. Restore the inherited interrupt mask afterwards.
        unsafe {
            asm!(
                "mrs {mask}, PRIMASK",
                "cpsid i",
                "mrs {msp}, MSP",
                mask = out(reg) primask,
                msp = out(reg) end,
                options(nostack, preserves_flags),
            );
            let mut next = low;
            while next < end && (next as *const u32).read_volatile() == STACK_PATTERN {
                next += size_of::<u32>();
            }
            end = next;
            asm!("msr PRIMASK, {}", in(reg) primask, options(nostack, preserves_flags));
        }
        fr29dp_msp_free_bytes.store((end - low) as u32, Relaxed);
        fr29dp_heartbeat.fetch_add(1, Relaxed);
    }

    #[cfg(psram_debug_probe)]
    fn psram_command_service() -> impl FnMut() {
        use fr8029dp_bringup::psram_probe::{prepare_retention, verify_retention};
        use fr8029dp_chip::psram::{Hardware, Limit, Psram};

        const CAPACITY: u32 = u32::from_le_bytes(*b"PSRM");
        const RETENTION: u32 = u32::from_le_bytes(*b"PSRW");
        const STEP_US: u64 = 20_000;
        const POLL_LIMIT: u32 = 120_000;

        let limit = |now_us| Limit::new(now_us + STEP_US, POLL_LIMIT);
        // Created on the debugger's request and kept across two heartbeat passes.
        let mut sleeping = None;
        move || {
            if let Some((mut ram, start, gated_at)) = sleeping.take() {
                let now = elapsed_us(start);
                let Some(elapsed) = now.checked_sub(gated_at) else {
                    fr29dp_psram_result.store(3, Relaxed);
                    return;
                };
                fr29dp_psram_gated_us.store(elapsed, Relaxed);
                record_psram(verify_retention(&mut ram, limit(u64::from(now))), 10, 9);
                return;
            }

            let command = fr29dp_psram_command.swap(0, Relaxed);
            if command != CAPACITY && command != RETENTION {
                return;
            }
            fr29dp_psram_fault.store(0, Relaxed);
            fr29dp_psram_gated_us.store(0, Relaxed);
            fr29dp_psram_result.store(1, Relaxed);
            let Some(start) = enable_cycle_clock() else {
                fr29dp_psram_result.store(3, Relaxed);
                return;
            };
            // Elapsed difference remains valid across one counter wrap, and
            // these heartbeat-driven commands run far inside its 178 s period.
            let now_us = move || u64::from(elapsed_us(start));
            // SAFETY: The debugger command requires identified and powered DP
            // hardware. This image alone owns QSPI1 and runs without DMA.
            let mut ram = Psram::new(unsafe { Hardware::claim(now_us) });
            if let Err(error) = ram.cold_start(limit(now_us())) {
                record_psram(Err(error), 2, 4);
                return;
            }
            if command == CAPACITY {
                record_psram(ram.probe_capacity(limit(now_us())), 2, 5);
                return;
            }
            match prepare_retention(&mut ram, limit(now_us())) {
                Ok(()) => {
                    sleeping = Some((ram, start, elapsed_us(start)));
                    fr29dp_psram_result.store(7, Relaxed);
                }
                Err(error) => record_psram(Err(error), 10, 8),
            }
        }
    }

    #[cfg(psram_debug_probe)]
    fn record_psram(
        result: Result<(), fr8029dp_chip::psram::Error<fr8029dp_chip::psram::HardwareError>>,
        success: u32,
        failed_stage: u32,
    ) {
        use fr8029dp_chip::psram::{Error, HardwareError};
        let code = match result {
            Ok(()) => success,
            Err(Error::ProbeMismatch) => 6,
            Err(Error::Controller(HardwareError::Fault(bits))) => {
                fr29dp_psram_fault.store(bits, Relaxed);
                failed_stage
            }
            Err(_) => failed_stage,
        };
        fr29dp_psram_result.store(code, Relaxed);
    }

    #[cfg(psram_debug_probe)]
    fn elapsed_us(start: u32) -> u32 {
        cycle_count().wrapping_sub(start) / (fr8029dp_bringup::CLOCK_HZ / 1_000_000)
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_fail(code: u32) -> ! {
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.fail(code);
        startup_status::record(Phase::Fault(code));
        // SAFETY: An unrecoverable fault ends the probe; it has no more tasks.
        unsafe { asm!("cpsid i", options(nomem, nostack)) };
        loop {
            // SAFETY: WFI leaves all registers and memory unchanged.
            unsafe { asm!("wfi", options(nomem, nostack, preserves_flags)) };
        }
    }

    #[panic_handler]
    fn panic(_: &PanicInfo<'_>) -> ! {
        fr29dp_fail(0x103)
    }
}
