//! FR8029DP reference A/B boot supervisor, entered from the ROM startup path.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    eprintln!("fr8029dp-ab-supervisor requires thumbv8m.main-none-eabi");
}

#[cfg(target_os = "none")]
mod xip_flash;

#[cfg(target_os = "none")]
mod device {
    use core::{
        arch::global_asm,
        panic::PanicInfo,
        sync::atomic::{AtomicU32, Ordering},
    };
    use fr8029dp_bringup::{
        ab_layout::{RELEASE_KEY_BYTES, SUPERVISOR, SUPERVISOR_IDENTITY, XIP_BASE},
        ab_ota::{BootError, BootTarget, WatchdogAction, prepare_boot},
    };
    use fr8029dp_chip::boot_watchdog;
    use p256::ecdsa::VerifyingKey;

    use super::xip_flash::{Flash, vector_table};

    global_asm!(
        ".equ EXTRA_SRAM_BANKS, 0",
        ".equ STACK_PATTERN, 0xa5a5a5a5",
        include_str!("startup.s"),
        options(raw),
    );

    #[used]
    #[unsafe(link_section = ".dp_release_key")]
    static RELEASE_KEY: [u8; RELEASE_KEY_BYTES] =
        *include_bytes!(concat!(env!("OUT_DIR"), "/dp-release-key.sec1"));

    #[used]
    #[unsafe(link_section = ".dp_boot_identity")]
    static BOOT_IDENTITY: [u8; SUPERVISOR_IDENTITY.len()] = SUPERVISOR_IDENTITY;

    #[unsafe(no_mangle)]
    static fr29dp_boot_status: AtomicU32 = AtomicU32::new(0);

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_main() -> ! {
        if vector_table() != XIP_BASE + SUPERVISOR.start {
            fr29dp_fail(1);
        }
        let Ok(key) = VerifyingKey::from_sec1_bytes(&RELEASE_KEY) else {
            fr29dp_fail(2);
        };
        let Ok(mut flash) = Flash::recover_at_reset() else {
            fr29dp_fail(3);
        };
        let target = prepare_boot(&mut flash, &key, |action| {
            // SAFETY: This boot stage is alone in privileged Thread mode. The
            // QSPI operations have returned with XIP available before each action.
            unsafe {
                match action {
                    WatchdogAction::Disarm => boot_watchdog::disarm(),
                    WatchdogAction::ArmTrial => boot_watchdog::arm(),
                }
            }
        });
        let vtor = match target {
            Ok(BootTarget::Confirmed(slot) | BootTarget::Trial(slot)) => slot.xip_start(),
            Err(BootError::Watchdog) => fr29dp_fail(4),
            Err(BootError::Update(_) | BootError::SelfTest) => fr29dp_fail(5),
        };
        // SAFETY: Authentication checked the full immutable XIP image and both
        // startup vectors. No peripheral users or competing bus masters run here.
        unsafe { boot_watchdog::handoff(vtor) }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fr29dp_fail(code: u32) -> ! {
        fr29dp_boot_status.store(code, Ordering::Relaxed);
        loop {
            core::hint::spin_loop();
        }
    }

    #[panic_handler]
    fn panic(_: &PanicInfo<'_>) -> ! {
        fr29dp_fail(6)
    }
}
