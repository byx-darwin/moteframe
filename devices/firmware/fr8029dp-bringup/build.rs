//! Build the FR8029DP startup, link configuration and optional FreeRTOS runtime.
use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "src/ab_ranges.rs"]
mod ab_ranges;

const SUPERVISOR: &str = "fr8029dp-ab-supervisor";
const BIN: &str = "fr8029dp-heartbeat";
const TARGET: &str = "thumbv8m.main-none-eabi";
const KERNEL_REVISION: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rustc-check-cfg=cfg(psram_debug_probe)");
    if env::var("CARGO_CFG_TARGET_OS")? != "none" {
        return Ok(());
    }
    if env::var("TARGET")? != TARGET {
        return Err(format!("the FR8029DP probe requires {TARGET}").into());
    }
    // A display board may hold QSPI1 across radio and heartbeat passes.
    if cfg!(all(feature = "psram", not(feature = "psram-display"))) {
        println!("cargo:rustc-cfg=psram_debug_probe");
    }
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let link = root.join("link.x");
    println!("cargo:rerun-if-changed={}", link.display());
    let central = env::var_os("CARGO_FEATURE_BLE_CENTRAL").is_some();
    let scan = env::var_os("CARGO_FEATURE_BLE_SCAN").is_some();
    let gatt_client = env::var_os("CARGO_FEATURE_BLE_GATT_CLIENT").is_some();
    let gatt_peripheral = env::var_os("CARGO_FEATURE_BLE_GATT_PERIPHERAL").is_some();
    let dual = env::var_os("CARGO_FEATURE_BLE_GATT_DUAL").is_some();
    let ab_slot = env::var_os("CARGO_FEATURE_AB_SLOT").is_some();
    let ble_ota = env::var_os("CARGO_FEATURE_BLE_AB_OTA").is_some();
    let supervisor = env::var_os("CARGO_FEATURE_AB_SUPERVISOR").is_some();
    #[cfg(feature = "ab-ota")]
    if ble_ota || supervisor {
        configure_release_key()?;
    }
    if supervisor {
        let link = root.join("boot-link.x");
        let address = ab_ranges::XIP_BASE + ab_ranges::SUPERVISOR.start;
        let size = ab_ranges::SUPERVISOR.end - ab_ranges::SUPERVISOR.start;
        println!("cargo:rerun-if-changed={}", link.display());
        println!("cargo:rustc-link-arg-bin={SUPERVISOR}=-T{}", link.display());
        println!("cargo:rustc-link-arg-bin={SUPERVISOR}=--nmagic");
        println!("cargo:rustc-link-arg-bin={SUPERVISOR}=--defsym=__dp_boot_start={address}");
        println!("cargo:rustc-link-arg-bin={SUPERVISOR}=--defsym=__dp_boot_capacity={size}");
    }
    if u8::from(gatt_client) + u8::from(gatt_peripheral) + u8::from(dual) > 1 {
        return Err("select exactly one FR8029DP GATT qualification profile".into());
    }
    let gatt = gatt_client || gatt_peripheral || dual;
    if env::var_os("CARGO_FEATURE_BLE_SERVICE_TIMING").is_some() && !gatt {
        return Err("ble-service-timing requires a FR8029DP GATT qualification profile".into());
    }
    let mut app_args = Vec::new();
    let freertos = env::var_os("CARGO_FEATURE_FREERTOS").is_some();
    if ab_slot {
        if !dual && !gatt_peripheral {
            return Err("ab-slot requires the FR8029DP Peripheral or dual-role profile".into());
        }
        configure_ab_slot(dual, freertos, &mut app_args)?;
    }
    if ble_ota {
        configure_ble_ota()?;
        if env::var_os("CARGO_FEATURE_BLE_OTA_UNIT_START").is_some() {
            configure_unit_start()?;
            app_args.push("--defsym=__dp_unit_start=1".into());
        }
        app_args.push("--defsym=__dp_ble_ota=1".into());
        app_args.push(format!(
            "--defsym=__dp_ota_device_offset={}",
            ab_ranges::APP_OTA_DEVICE_OFFSET
        ));
    }
    if gatt {
        app_args.push("--defsym=__dp_ble_gatt=1".into());
        if freertos {
            app_args.push("--defsym=__dp_gatt_freertos=1".into());
        }
    } else if central {
        app_args.push("--defsym=__dp_ble_central=1".into());
    } else if scan {
        app_args.push("--defsym=__dp_ble_scan=1".into());
    }
    if dual {
        app_args.push("--defsym=__dp_ble_dual=1".into());
    }
    app_args.push(format!("-T{}", link.display()));
    app_args.push("--nmagic".into());
    if freertos {
        let heartbeat_words = if ble_ota {
            8192
        } else if dual {
            3584
        } else if gatt_client {
            2560
        } else if gatt {
            2432
        } else if central {
            768
        } else if scan {
            512
        } else {
            256
        };
        build_freertos(&root, heartbeat_words, &mut app_args)?;
    }

    let extra_bank_mask = if gatt {
        0x18
    } else if central {
        0x08
    } else {
        0
    };
    publish_application_link(&root, &app_args, extra_bank_mask)
}

fn publish_application_link(
    root: &Path,
    args: &[String],
    extra_bank_mask: u8,
) -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let startup = root.join("src/startup.s");
    println!("cargo::rerun-if-changed={}", startup.display());
    let assembly = fs::read_to_string(startup)?;
    let startup_path = out.join("dp-app-startup.s");
    fs::write(
        &startup_path,
        format!(
            ".equ STACK_PATTERN, 0xa5a5a5a5\n.equ EXTRA_SRAM_BANKS, {extra_bank_mask}\n{assembly}"
        ),
    )?;

    // Each line is one complete argument. Paths may contain spaces.
    if args.iter().any(|arg| arg.contains(['\r', '\n'])) {
        return Err("FR8029DP linker arguments cannot contain a line break".into());
    }
    let args_path = out.join("dp-app-link-args.txt");
    fs::write(&args_path, args.join("\n") + "\n")?;
    for arg in args {
        println!("cargo::rustc-link-arg-bin={BIN}={arg}");
    }
    println!("cargo::metadata=APP_LINK_ARGS={}", args_path.display());
    println!("cargo::metadata=APP_STARTUP={}", startup_path.display());
    Ok(())
}

#[cfg(feature = "ab-ota")]
fn configure_release_key() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FR29DP_RELEASE_PUBLIC_KEY");
    let key = PathBuf::from(env::var("FR29DP_RELEASE_PUBLIC_KEY")?).canonicalize()?;
    println!("cargo:rerun-if-changed={}", key.display());
    let key_bytes = fs::read(key)?;
    if key_bytes.len() != 65
        || key_bytes[0] != 4
        || p256::ecdsa::VerifyingKey::from_sec1_bytes(&key_bytes).is_err()
    {
        return Err(
            "FR29DP_RELEASE_PUBLIC_KEY must be a valid uncompressed SEC1 P-256 public key".into(),
        );
    }
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("dp-release-key.sec1"),
        key_bytes,
    )?;
    Ok(())
}

fn configure_ble_ota() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FR29DP_OTA_DEVICE_ID");
    let id = env::var("FR29DP_OTA_DEVICE_ID")?;
    if id.len() != 16 || !id.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err("FR29DP_OTA_DEVICE_ID requires 16 hexadecimal digits".into());
    }
    let id = u64::from_str_radix(&id, 16)?;
    if id == 0 || id == u64::MAX {
        return Err("select a non-reserved FR29DP_OTA_DEVICE_ID".into());
    }
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let mut device = [0; ab_ranges::OTA_DEVICE_RECORD_BYTES];
    let (tag, value) = device.split_at_mut(ab_ranges::OTA_DEVICE_TAG.len());
    tag.copy_from_slice(&ab_ranges::OTA_DEVICE_TAG);
    value.copy_from_slice(&id.to_be_bytes());
    fs::write(out.join("dp-device-id.bin"), device)?;
    Ok(())
}

fn configure_unit_start() -> Result<(), Box<dyn Error>> {
    fn hex(name: &str, digits: usize) -> Result<u64, Box<dyn Error>> {
        println!("cargo:rerun-if-env-changed={name}");
        let value = env::var(name).map_err(|_| format!("set {name} for unit startup"))?;
        if value.len() != digits || !value.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(format!("{name} requires {digits} hexadecimal digits").into());
        }
        Ok(u64::from_str_radix(&value, 16)?)
    }

    let timing = u32::try_from(hex("FR29DP_BLE_EVENT_TIMING", 8)?)?;
    if matches!(timing, 0 | u32::MAX) {
        return Err("select a qualified FR29DP_BLE_EVENT_TIMING".into());
    }
    let address = hex("FR29DP_BLE_STATIC_ADDRESS", 12)?;
    const RANDOM_MASK: u64 = (1 << 46) - 1;
    if address >> 46 != 3 || matches!(address & RANDOM_MASK, 0 | RANDOM_MASK) {
        return Err(
            "FR29DP_BLE_STATIC_ADDRESS must be a non-reserved static random address".into(),
        );
    }
    println!("cargo:rerun-if-env-changed=FR29DP_FT_SHA256");
    let digest =
        env::var("FR29DP_FT_SHA256").map_err(|_| "set FR29DP_FT_SHA256 for unit startup")?;
    if digest.len() != 64 || !digest.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err("FR29DP_FT_SHA256 requires 64 hexadecimal digits".into());
    }
    let mut profile = [0; ab_ranges::UNIT_PROFILE_BYTES];
    profile[..4].copy_from_slice(&ab_ranges::UNIT_PROFILE_TAG);
    profile[4..8].copy_from_slice(&timing.to_le_bytes());
    profile[8..14].copy_from_slice(&address.to_le_bytes()[..6]);
    for (byte, pair) in profile[14..]
        .iter_mut()
        .zip(digest.as_bytes().as_chunks::<2>().0)
    {
        *byte = u8::from_str_radix(std::str::from_utf8(pair)?, 16)?;
    }
    let out = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(out.join("dp-unit-start.bin"), profile)?;
    Ok(())
}

fn configure_ab_slot(
    dual: bool,
    freertos: bool,
    app_args: &mut Vec<String>,
) -> Result<(), Box<dyn Error>> {
    use ab_ranges::{CLASS, IDENTITY_BYTES, LAYOUT_VERSION, SLOT_A, SLOT_B, XIP_BASE};

    println!("cargo:rerun-if-env-changed=FR29DP_AB_SLOT");
    println!("cargo:rerun-if-env-changed=FR29DP_RELEASE_SEQUENCE");
    let (slot, range) = match env::var("FR29DP_AB_SLOT").as_deref() {
        Ok("A") => (1, SLOT_A),
        Ok("B") => (2, SLOT_B),
        _ => return Err("set FR29DP_AB_SLOT to A or B".into()),
    };
    let release = env::var("FR29DP_RELEASE_SEQUENCE")?.parse::<u32>()?;
    if release == 0 {
        return Err("FR29DP_RELEASE_SEQUENCE must be a positive u32".into());
    }
    let mut identity = [0; IDENTITY_BYTES];
    identity[..4].copy_from_slice(b"DPAB");
    identity[4..6].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    identity[6] = 1 + u8::from(freertos);
    identity[7] = 1 + u8::from(dual);
    identity[8] = slot;
    identity[12..16].copy_from_slice(&release.to_le_bytes());
    identity[16..].copy_from_slice(&CLASS);
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("dp-identity.bin"),
        identity,
    )?;
    let start = XIP_BASE + range.start;
    let end = XIP_BASE + range.end;
    app_args.push(format!("--defsym=__dp_ab_start={start}"));
    app_args.push(format!("--defsym=__dp_ab_end={end}"));
    Ok(())
}

fn build_freertos(
    root: &Path,
    heartbeat_words: u32,
    app_args: &mut Vec<String>,
) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FREERTOS_KERNEL_DIR");
    println!("cargo:rerun-if-env-changed=FREERTOS_CLANG");
    let kernel = PathBuf::from(
        env::var_os("FREERTOS_KERNEL_DIR")
            .ok_or("set FREERTOS_KERNEL_DIR to a FreeRTOS-Kernel V11.2.0 Git checkout")?,
    )
    .canonicalize()?;
    let rev = Command::new("git")
        .arg("-C")
        .arg(&kernel)
        .args(["rev-parse", "HEAD"])
        .output()?;
    if !rev.status.success() || String::from_utf8_lossy(&rev.stdout).trim() != KERNEL_REVISION {
        return Err(format!("FreeRTOS-Kernel V11.2.0 ({KERNEL_REVISION}) required").into());
    }
    let config = root.join("freertos");
    let runtime = root.join("../../runtimes/freertos");
    let includes = kernel.join("include");
    let port = kernel.join("portable/GCC/ARM_CM33_NTZ/non_secure");
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let clang = env::var_os("FREERTOS_CLANG").unwrap_or_else(|| "clang".into());
    for dir in [&config, &runtime, &includes, &port] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    for (source, name) in [
        (kernel.join("tasks.c"), "tasks.o"),
        (kernel.join("list.c"), "list.o"),
        (port.join("port.c"), "port.o"),
        (port.join("portasm.c"), "portasm.o"),
        (config.join("heartbeat.c"), "heartbeat.o"),
    ] {
        let object = out.join(name);
        println!("cargo:rerun-if-changed={}", source.display());
        let mut command = Command::new(&clang);
        if name == "heartbeat.o" {
            command.arg(format!("-DFR29DP_HEARTBEAT_STACK_WORDS={heartbeat_words}"));
        }
        let status = command
            .args([
                "--target=thumbv8m.main-none-eabi",
                "-mcpu=cortex-m33",
                "-mthumb",
                "-mfloat-abi=soft",
                "-std=c11",
                "-Os",
                "-ffreestanding",
                "-ffunction-sections",
                "-fdata-sections",
                "-fno-unwind-tables",
                "-fno-asynchronous-unwind-tables",
                "-Werror=implicit-function-declaration",
            ])
            .arg("-I")
            .arg(&config)
            .arg("-I")
            .arg(&runtime)
            .arg("-I")
            .arg(&includes)
            .arg("-I")
            .arg(&port)
            .arg("-isystem")
            .arg(config.join("freestanding"))
            .arg("-c")
            .arg(&source)
            .arg("-o")
            .arg(&object)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("clang failed on {}", source.display())).into());
        }
        app_args.push(object.display().to_string());
    }
    Ok(())
}
