//! Final binary owns the synthetic memory map and its only kernel build.
use moteframe_firmware_build::{Profile, build_mh1902t};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let policy = r"
MEMORY {
    IMAGE (rx) : ORIGIN = 0x00000000, LENGTH = 64K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 64K
}
__stack_bottom = __stack_top - 2048;
";
    let script = PathBuf::from(env::var("OUT_DIR")?).join("model.x");
    fs::write(&script, [policy, mh1902t_rt::LINKER_SCRIPT].concat())?;
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-link-arg-bin=freertos-task=-T{}",
        script.display()
    );
    println!("cargo:rustc-link-arg-bin=freertos-task=--nmagic");
    build_mh1902t("freertos-task", "policy/policy.c".as_ref(), Profile::Model)
}
