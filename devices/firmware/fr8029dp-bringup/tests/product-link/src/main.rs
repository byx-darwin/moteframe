//! Standalone product entry used by the signed OTA build regression.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use core::{
        arch::{asm, global_asm},
        panic::PanicInfo,
    };

    use fr8029dp_bringup::{
        board_work::{BoardWork, WorkWindow},
        radio_runtime,
        startup_status::{self, Phase},
    };

    global_asm!(include_str!(env!("FR29DP_APP_STARTUP")), options(raw));

    struct FixtureBoard;

    impl BoardWork for FixtureBoard {
        fn step(&mut self, _window: WorkWindow<'_>) {}

        fn check_trial(&mut self) -> bool {
            true
        }
    }

    #[cfg(feature = "freertos")]
    unsafe extern "C" {
        fn fr29dp_start_scheduler() -> !;
        fn vTaskDelay(ticks: u32);
    }

    fn run_board() -> ! {
        let mut board = FixtureBoard;
        loop {
            // SAFETY: The linked FR8029DP startup owns the vectors and this
            // foreground is the sole owner of the qualified radio and OTA NOR.
            unsafe { radio_runtime::service(&mut board) };
            #[cfg(feature = "freertos")]
            // SAFETY: The bridge starts this task on the static FreeRTOS kernel.
            unsafe {
                vTaskDelay(100);
            }
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_main() -> ! {
        #[cfg(feature = "freertos")]
        // SAFETY: Startup completed and this entry starts the scheduler once.
        unsafe {
            startup_status::record(Phase::StartingScheduler);
            fr29dp_start_scheduler()
        }
        #[cfg(not(feature = "freertos"))]
        {
            startup_status::record(Phase::BareRunning);
            run_board()
        }
    }

    #[cfg(feature = "freertos")]
    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_heartbeat_task(_: *mut core::ffi::c_void) -> ! {
        startup_status::record(Phase::FreeRtosRunning);
        run_board()
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_fail(code: u32) -> ! {
        startup_status::record(Phase::Fault(code));
        // SAFETY: The firmware is already in a terminal error path.
        unsafe { asm!("cpsid i", options(nomem, nostack)) };
        loop {
            core::hint::spin_loop();
        }
    }

    #[panic_handler]
    fn panic(_: &PanicInfo<'_>) -> ! {
        fr29dp_fail(0x103)
    }
}
