//! Link an independently granted FR8026D maintenance image with provisioned identity.
#[allow(
    dead_code,
    reason = "slot, journal and manifest ranges are validated by the common parser and consumed by the storage build"
)]
#[path = "../../fr8026d-bringup/build/product_map.rs"]
mod product_map;
use std::{env, error::Error, fs, path::PathBuf};

pub fn configure() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FR26_PRODUCT_MAP");
    println!("cargo:rerun-if-env-changed=FR26_MAINTENANCE_CREDENTIAL_OFFSET");
    let path =
        PathBuf::from(env::var_os("FR26_PRODUCT_MAP").ok_or("FR26_PRODUCT_MAP is required")?);
    println!("cargo:rerun-if-changed={}", path.display());
    let map = product_map::parse(&fs::read_to_string(path)?)?;
    let addr = env::var("FR26_MAINTENANCE_CREDENTIAL_OFFSET")?;
    let offset = u32::from_str_radix(addr.trim_start_matches("0x"), 16)?;
    let end = offset
        .checked_add(132) // credentials::RECORD_BYTES, including its final commit marker
        .ok_or("credential record overflow")?;
    if !map
        .reserved
        .iter()
        .any(|r| r.start <= offset && end <= r.end)
    {
        return Err("credential record must fit one reserved board region".into());
    }
    let data_start = map
        .powered_sram
        .start
        .max(0x2000_1a00)
        .next_multiple_of(512);
    if data_start >= map.stack.start || map.stack.start - data_start < 2048 {
        return Err(
            "link map leaves no SRAM0 data and emergency vector region below the stack".into(),
        );
    }
    if env::var("FR26_BLE_EVENT_TIMING").ok().is_none_or(|s| {
        s.len() != 8 || !matches!(u32::from_str_radix(&s,16),Ok(n) if n!=0 && n!=u32::MAX)
    }) {
        return Err("FR26_BLE_EVENT_TIMING requires a board-qualified eight-digit hex word".into());
    }
    println!("cargo:rerun-if-env-changed=FR26_BLE_EVENT_TIMING");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("no build directory")?);
    let step = map
        .erase_us
        .checked_add(map.program_us)
        .ok_or("erase/program time overflow")?
        .max(map.scan_us)
        .max(map.journal_us);
    let interval = (u64::from(step) + 15_000).next_multiple_of(1250);
    if interval + 5000 > 4_000_000 {
        return Err("flash grant exceeds the permitted BLE connection interval".into());
    }
    fs::write(
        out.join("fr26-maintenance-interval.rs"),
        format!("0x{:04x}_{:04x}", interval >> 16, interval & 0xffff),
    )?;
    fs::write(
        out.join("fr26-credential-offset.rs"),
        format!("0x{:04x}_{:04x}", offset >> 16, offset & 0xffff),
    )?;
    for (symbol, value) in [
        ("__maintenance_start", 0x1000_0000 + map.maintenance.start),
        ("__maintenance_end", 0x1000_0000 + map.maintenance.end),
        ("__fr26_data_start", data_start),
        ("__fr26_stack_start", map.stack.start),
        ("__fr26_stack_end", map.stack.end),
    ] {
        println!("cargo:rustc-link-arg-bin=fr8026d-ble=--defsym={symbol}={value}");
    }
    Ok(())
}
