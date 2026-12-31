//! Explicit, disjoint simulator and SDK reference links.
use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let (script, binary) = match (
        env::var_os("CARGO_FEATURE_OFFLINE_MODEL"),
        env::var_os("CARGO_FEATURE_SDK_REFERENCE"),
        env::var_os("CARGO_FEATURE_SDK_REPLAY"),
    ) {
        (Some(_), None, None) => ("model.x", "mh1902t-model"),
        (None, Some(_), None) => ("reference.x", "mh1902t-reference"),
        (None, None, Some(_)) => ("reference.x", "mh1902t-replay"),
        (None, None, None) => {
            return Err("MH1902T requires offline-model, sdk-reference or sdk-replay".into());
        }
        _ => return Err("conflicting MH1902T profiles".into()),
    };
    if script == "model.x"
        && ["I2C", "SPI", "PWM", "WATCHDOG", "ADC", "UART1", "UART2"]
            .iter()
            .any(|f| env::var_os(format!("CARGO_FEATURE_{f}")).is_some())
    {
        return Err("optional peripherals require sdk-reference or sdk-replay".into());
    }
    // Only this bench profile may keep running after an optional startup error.
    if env::var_os("CARGO_FEATURE_UART1_RX_DIAG").is_some()
        && ["I2C", "SPI", "PWM", "WATCHDOG", "ADC", "UART2"]
            .iter()
            .any(|f| env::var_os(format!("CARGO_FEATURE_{f}")).is_some())
    {
        return Err("uart1-rx-diag requires a standalone receiver".into());
    }
    if env::var("TARGET")? != "thumbv7m-none-eabi" {
        return Err("MH1902T requires thumbv7m-none-eabi".into());
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing project path")?);
    println!("cargo:rerun-if-changed={script}");
    if env::var_os("CARGO_FEATURE_SDK_REPLAY").is_some()
        && (env::var_os("CARGO_FEATURE_UART1").is_some()
            || env::var_os("CARGO_FEATURE_UART2").is_some())
    {
        let overlay = root.join("uart1_replay.x");
        println!("cargo:rerun-if-changed=uart1_replay.x");
        println!("cargo:rustc-link-arg-bin={binary}=-T{}", overlay.display());
    }
    // The final image owns its partition, any simulator overlay and all link arguments.
    let sections = if script == "model.x" {
        mh1902t_rt::SECTIONS
    } else {
        mh1902t_rt::LINKER_SCRIPT
    };
    let layout = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?).join(script);
    let policy = fs::read_to_string(root.join(script))?;
    fs::write(&layout, format!("{policy}\n{sections}"))?;
    println!("cargo:rustc-link-arg-bin={binary}=-T{}", layout.display());
    println!("cargo:rustc-link-arg-bin={binary}=--nmagic");
    #[cfg(feature = "freertos")]
    build_kernel(binary, &root)?;
    Ok(())
}

#[cfg(feature = "freertos")]
fn build_kernel(binary: &str, root: &std::path::Path) -> Result<(), Box<dyn Error>> {
    use moteframe_firmware_build::{Profile, build_mh1902t};

    let profile = if cfg!(feature = "offline-model") {
        Profile::Model
    } else if cfg!(feature = "uart1-rx-diag") {
        // Keep the diagnostic image within two application sectors.
        Profile::CompactReference
    } else {
        Profile::Reference
    };
    build_mh1902t(binary, &root.join("freertos/heartbeat.c"), profile)
}
