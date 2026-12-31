//! Emit link arguments only for the synthetic firmware binary.
#[cfg(not(feature = "startup"))]
fn main() {}

#[cfg(feature = "startup")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, fs, path::PathBuf};

    if env::var("TARGET")? != "thumbv7m-none-eabi" {
        return Err("MH1902T startup requires thumbv7m-none-eabi".into());
    }
    // Deliberately different from the reference image. Not a board map.
    let policy = r"
MEMORY {
    IMAGE (rx) : ORIGIN = 0x01002000, LENGTH = 16K
    RAM (rw) : ORIGIN = 0x20000000, LENGTH = 32K
}
__stack_bottom = __stack_top - 2048;
";
    let script = PathBuf::from(env::var("OUT_DIR")?).join("standalone.x");
    fs::write(&script, [policy, mh1902t_rt::LINKER_SCRIPT].concat())?;
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-link-arg-bin=external-mh1902t-startup=-T{}",
        script.display()
    );
    // Keep ELF headers out of the load image below the application vector table.
    println!("cargo:rustc-link-arg-bin=external-mh1902t-startup=--nmagic");
    Ok(())
}
