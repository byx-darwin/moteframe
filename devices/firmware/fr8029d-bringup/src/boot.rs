//! Independent layout-v2 FR8029D boot supervisor.
#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(target_arch = "arm", no_main)]

#[cfg(not(target_arch = "arm"))]
fn main() {
    eprintln!("fr8029d-boot runs on thumbv8m.main-none-eabi");
}

#[cfg(target_arch = "arm")]
mod embedded {
    use core::{arch::global_asm, panic::PanicInfo};
    use fr8029d_bringup::{
        boot_hardware::with_journal,
        boot_journal,
        boot_policy::{BootAction, Image},
    };
    use fr8029d_chip::boot_watchdog;

    global_asm!(include_str!("startup.s"), options(raw));
    global_asm!(include_str!("boot_handoff.s"), options(raw));

    unsafe extern "C" {
        static __stack_bottom: u8;
        fn fr29_chainload(vtor: u32) -> !;
    }

    fn valid(image: Image) -> bool {
        // SAFETY: The policy bounds the entire image to mapped NOR. The
        // supervisor owns Flash and reads only while QSPI is idle.
        let bytes = unsafe {
            core::slice::from_raw_parts(
                image.slot().xip_address() as *const u8,
                image.length() as usize,
            )
        };
        image.verify(bytes).is_ok()
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr8029d_probe_main(boot_vtor: u32) -> ! {
        // SAFETY: Reset_Handler enters privileged Thread mode on the boot stack.
        unsafe {
            core::arch::asm!("msr MSPLIM, {limit}", limit = in(reg) &raw const __stack_bottom,
                options(nostack, preserves_flags));
        }
        // SAFETY: The supervisor is the only PMU and Flash owner at this point.
        if boot_vtor != fr8029d_bringup::XIP_ENTRY || !unsafe { boot_watchdog::disarm() } {
            park();
        }
        // SAFETY: Startup initialized SRAM, with IRQs, radio and DMA inactive.
        let Some(Some((image, trial))) = (unsafe {
            with_journal(|flash| {
                let record = boot_journal::load(flash).ok()??;
                let confirmed = record.state.confirmed();
                if !valid(confirmed) {
                    return None;
                }
                if let BootAction::PersistAttempt { state, trial, .. } = record.state.boot_action()
                    && valid(trial)
                    && boot_journal::append(flash, Some(record), state).is_ok()
                {
                    return Some((trial, Some(confirmed)));
                }
                Some((confirmed, None))
            })
        }) else {
            park();
        };
        let image = match trial {
            // SAFETY: The QSPI window ended and the PMU port is still exclusive.
            Some(fallback) if !unsafe { boot_watchdog::arm() } => {
                // A failed enable readback may still leave the watchdog armed.
                // SAFETY: The supervisor still owns the PMU port.
                if !unsafe { boot_watchdog::disarm() } {
                    park();
                }
                fallback
            }
            _ => image,
        };
        // SAFETY: The selected image, MSP and Thumb reset entry were verified.
        unsafe { fr29_chainload(image.slot().xip_address()) }
    }

    #[panic_handler]
    fn panic(_: &PanicInfo<'_>) -> ! {
        park()
    }

    fn park() -> ! {
        loop {
            core::hint::spin_loop();
        }
    }
}
