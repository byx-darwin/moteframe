//! No implicit host script, kernel, startup, vendor library or HEX conversion.
fn main() {
    println!("cargo:rerun-if-changed=sram.x");
    if std::env::var("TARGET").as_deref() == Ok("thumbv7m-none-eabi") {
        for arg in ["-Tsram.x", "--emit-relocs", "--nmagic", "--fatal-warnings"] {
            println!("cargo:rustc-link-arg-bin=diagnostic={arg}");
        }
    }
}
