use std::{env, fs};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::var("CARGO_CFG_TARGET_OS")? != "none" || !cfg!(feature = "signed-ota") {
        return Ok(());
    }

    let args = env::var("DEP_FR8029DP_BRINGUP_APP_LINK_ARGS")?;
    let startup = env::var("DEP_FR8029DP_BRINGUP_APP_STARTUP")?;
    println!("cargo::rerun-if-changed={args}");
    println!("cargo::rerun-if-changed={startup}");
    for arg in fs::read_to_string(args)?.lines() {
        println!("cargo::rustc-link-arg-bin=fr8029dp-product-link={arg}");
    }
    println!("cargo::rustc-env=FR29DP_APP_STARTUP={startup}");
    Ok(())
}
