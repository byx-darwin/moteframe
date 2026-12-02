#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(target_arch = "arm", no_main)]
#[cfg(target_arch = "arm")]
#[path = "../runtime.rs"]
mod runtime;
#[cfg(target_arch = "arm")]
#[unsafe(no_mangle)]
pub extern "C" fn fr26_main() -> ! {
    // SAFETY: The product loader enters this SRAM0-only image with its stack and vectors
    // initialized and the map's NOR, power, ownership and watchdog requirements fulfilled.
    match unsafe { fr8026d_bringup::product::hardware::supervise() } {
        Ok(never) => match never {},
        Err(_) => fr8026d_bringup::fr26_fail(0xb026),
    }
}
#[cfg(not(target_arch = "arm"))]
fn main() {
    eprintln!("fr8026d-boot targets thumbv8m.main-none-eabi");
}
