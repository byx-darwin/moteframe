//! The reset region is a synthetic budget, not a ROM header.
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("TARGET")? != "thumbv7m-none-eabi" {
        return Ok(());
    }
    let origin = if cfg!(feature = "mps2") {
        0x0010_1000
    } else {
        0x0100_1000
    };
    let policy = format!(
        r"
MEMORY {{
    IMAGE (rx) : ORIGIN = {origin:#010x}, LENGTH = 60K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 64K
}}
__stack_bottom = __stack_top - 32768;
"
    );
    let path = PathBuf::from(env::var("OUT_DIR")?).join("loader.x");
    fs::write(&path, policy + mh1902t_rt::LINKER_SCRIPT)?;
    println!("cargo:rustc-link-arg-bin=loader=-T{}", path.display());
    println!("cargo:rustc-link-arg-bin=loader=--nmagic");
    Ok(())
}
