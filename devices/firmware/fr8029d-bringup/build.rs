//! Select the FR8029D memory layout and build the opt-in `FreeRTOS` kernel.
#[cfg(all(
    feature = "wearable-product-ota",
    not(feature = "wearable-secure-probe"),
    any(feature = "ble-gatt-ota", feature = "ble-gatt-ota-ab")
))]
compile_error!(
    "Product OTA requires authenticated GATT ingress; select the maintenance OTA image separately."
);

#[cfg(all(
    feature = "mic1-acquisition",
    any(feature = "ble-gatt-ota", feature = "ble-gatt-ota-ab")
))]
compile_error!("Select either mic1-acquisition or ble-gatt-ota");
#[cfg(all(
    feature = "ble-gatt-ota-ab",
    not(any(feature = "boot-slot-a", feature = "boot-slot-b"))
))]
compile_error!("Select boot-slot-a or boot-slot-b with ble-gatt-ota-ab");
#[cfg(all(feature = "boot-slot-a", feature = "boot-slot-b"))]
compile_error!("Select one layout-v2 application slot per build");
#[cfg(all(
    any(feature = "boot-slot-a", feature = "boot-slot-b"),
    any(feature = "ble-gatt-ota", feature = "mic1-config-layout-v1")
))]
compile_error!("Layout-v1 OTA and configuration firmware require the v1 application entry");

#[cfg(all(feature = "wearable-guest-probe", feature = "ota-v1"))]
compile_error!(
    "The unprovisioned wearable bench profile cannot expose the OTA maintenance service"
);

// Both bins use the same controller/GATT runner. Select a single hardware backend.
const BLE_BIN: &str = if cfg!(feature = "fr8026d-radio") {
    "fr8026d-ble"
} else {
    "fr8029d-ble-adv"
};

#[cfg(all(
    feature = "fr8026d-radio",
    any(
        feature = "probe",
        feature = "ble-gatt-xip",
        feature = "boot-supervisor",
        feature = "ota-v1",
        feature = "touchkey-feedback",
        feature = "mic1-acquisition",
        feature = "i2c0-probe",
        feature = "ble-gatt-mac-probe",
        feature = "wearable-guest-probe"
    )
))]
compile_error!(
    "FR8026D SRAM GATT requires its own board identity; FR8029D Flash layouts, EVB peripherals, and product profiles require separate images."
);

#[cfg(all(
    feature = "ble-central-board",
    any(feature = "fr8026d-backend", feature = "ble-gatt-dle")
))]
compile_error!("Select the FR8029D short-packet board backend for ble-central-board");

#[cfg(all(
    feature = "ble-peripheral",
    any(
        feature = "ble-dual-role",
        feature = "ble-central-board",
        feature = "ble-dual-role-runner",
        feature = "ble-ota-role-switch"
    )
))]
compile_error!("Select one BLE role profile per firmware image");

#[cfg(all(
    feature = "ble-signed-release",
    not(any(feature = "ble-peripheral-signed", feature = "ble-dual-role-signed"))
))]
compile_error!("Select ble-peripheral-signed or ble-dual-role-signed");

use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::Command,
};

const FREERTOS_REVISION: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";

#[cfg(feature = "wearable-secure-probe")]
#[path = "build/wearable_fixture.rs"]
mod wearable_fixture;

#[cfg(feature = "fr8026d-maintenance")]
#[path = "build/fr26_maintenance.rs"]
mod fr26_maintenance;

// Use the same PHY policy for the radio and the Mac GATT cache identity.
// The pinned Peripheral predates the signed profile and stays at 1M.
const FIXED_1M: bool = cfg!(any(
    feature = "ble-gatt-1m-only",
    all(
        feature = "ble-peripheral",
        not(feature = "ble-peripheral-signed")
    )
));

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rustc-check-cfg=cfg(fr29_fixed_1m)");
    if FIXED_1M {
        println!("cargo:rustc-cfg=fr29_fixed_1m");
    }
    let target = env::var("TARGET")?;
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    if cfg!(feature = "boot-supervisor") && target == "thumbv8m.main-none-eabi" {
        println!("cargo:rerun-if-changed=boot-link.x");
        link_probe("fr8029d-boot", &manifest_dir.join("boot-link.x"), false);
    }
    let startup_probe = env::var_os("CARGO_FEATURE_PROBE").is_some();
    let advertising_probe = env::var_os("CARGO_FEATURE_BLE_ADV_PROBE").is_some();
    let scan_probe = cfg!(feature = "ble-passive-scan-probe");
    let central_probe = cfg!(feature = "ble-central-sram-probe");
    if !startup_probe && !advertising_probe && !scan_probe && !central_probe {
        return Ok(());
    }
    if target != "thumbv8m.main-none-eabi" {
        return Err("the probe requires --target thumbv8m.main-none-eabi".into());
    }
    validate_touch_profile()?;
    #[cfg(feature = "wearable-secure-probe")]
    {
        println!("cargo:rerun-if-env-changed=FR29_WEARABLE_CREDENTIAL");
        let requested =
            env::var_os("FR29_WEARABLE_CREDENTIAL").ok_or("missing private device fixture")?;
        let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing private build directory")?);
        // Include enclosing checkouts when building from a project-local worktree.
        let repo = manifest_dir
            .ancestors()
            .filter(|p| p.join(".git").exists())
            .last()
            .unwrap_or_else(|| manifest_dir.ancestors().nth(3).unwrap_or(&manifest_dir));
        let fixture = wearable_fixture::validate(Path::new(&requested), &out, repo)?;
        println!("cargo:rerun-if-changed={}", fixture.display());
        println!(
            "cargo:rustc-env=FR29_WEARABLE_CREDENTIAL_FILE={}",
            fixture.display()
        );
        println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_wearable_secure=1");
    }

    #[cfg(feature = "ble-gatt-ota")]
    pin_ota_image()?;
    #[cfg(feature = "ble-gatt-ota-ab")]
    pin_ab_image(&manifest_dir)?;
    #[cfg(feature = "fr8026d-maintenance")]
    fr26_maintenance::configure()?;
    let script = manifest_dir.join(if cfg!(feature = "fr8026d-maintenance") {
        "fr26-maintenance.x"
    } else {
        "link.x"
    });
    if central_probe {
        println!("cargo:rustc-link-arg-bin=fr8029d-ble-central=--defsym=__central_sram_probe=1");
        link_probe("fr8029d-ble-central", &manifest_dir.join("link.x"), true);
    }
    if scan_probe {
        link_probe("fr8029d-ble-scan", &manifest_dir.join("link.x"), true);
    }
    println!("cargo:rerun-if-changed={}", script.display());
    println!("cargo:rerun-if-changed=link.x");
    if startup_probe {
        if cfg!(feature = "wearable-vector-probe") {
            println!("cargo:rustc-link-arg-bin=fr8029d-bringup=--defsym=__wide_sram_probe=1");
        }
        link_probe(
            "fr8029d-bringup",
            &script,
            env::var_os("CARGO_FEATURE_RAM_PROBE").is_some(),
        );
    }
    if advertising_probe {
        if cfg!(feature = "fr8026d-radio") {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__fr26_radio=1");
        }
        if cfg!(any(feature = "boot-slot-a", feature = "boot-slot-b")) {
            let (start, end) = if cfg!(feature = "boot-slot-a") {
                ("0x10006000", "0x1003c000")
            } else {
                ("0x10042000", "0x10078000")
            };
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__boot_slot_start={start}");
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__boot_slot_end={end}");
        }
        let connect_probe = env::var_os("CARGO_FEATURE_BLE_CONNECT_PROBE").is_some();
        let gatt_board = env::var_os("CARGO_FEATURE_BLE_GATT_BOARD").is_some();
        let gatt_xip = env::var_os("CARGO_FEATURE_BLE_GATT_XIP").is_some();
        let advertising_in_sram =
            !gatt_xip && (connect_probe || env::var_os("CARGO_FEATURE_BLE_ADV_COLD_XIP").is_none());
        configure_gatt(gatt_board, connect_probe);
        if env::var_os("CARGO_FEATURE_BLE_GATT_FREERTOS").is_some() {
            build_freertos(&manifest_dir)?;
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_freertos=1");
        }
        link_probe(
            BLE_BIN,
            &script,
            advertising_in_sram && !cfg!(feature = "fr8026d-maintenance"),
        );
    }
    Ok(())
}

fn configure_gatt(gatt_board: bool, connect_probe: bool) {
    if gatt_board {
        if cfg!(feature = "wearable-guest-probe") {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_wearable_guest=1");
        }
        if cfg!(feature = "ble-dual-role") {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_dual_role=1");
        }
        if cfg!(feature = "m4-peripherals") {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_m4=1");
        }
        if env::var_os("CARGO_FEATURE_MIC1_ACQUISITION").is_some() {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_mic1=1");
        }
        if env::var_os("CARGO_FEATURE_BLE_GATT_DLE").is_some() {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_dle=1");
        }
        println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_board_probe=1");
        if env::var_os("CARGO_FEATURE_BLE_GATT_EVENT_DRIVEN").is_some() {
            println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_event_wake=1");
        }
    } else if connect_probe {
        println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__wide_sram_probe=1");
    }
}

fn validate_touch_profile() -> Result<(), &'static str> {
    if !cfg!(feature = "touchkey-feedback") {
        return Ok(());
    }
    if !cfg!(feature = "ble-gatt-board") {
        return Err("touchkey-feedback requires the ble-gatt-board firmware entry");
    }
    if cfg!(any(feature = "ble-gatt-ota", feature = "ble-gatt-ota-ab")) {
        return Err("touchkey-feedback and ble-gatt-ota require separate firmware images");
    }
    if cfg!(all(
        feature = "m4-peripherals",
        feature = "mic1-acquisition"
    )) {
        return Err("m4-peripherals and mic1-acquisition require separate firmware images");
    }
    if cfg!(all(
        feature = "m4-peripherals",
        feature = "ble-gatt-dle",
        not(feature = "ble-gatt-xip")
    )) {
        return Err("m4-peripherals with long BLE packets requires a Flash image");
    }
    if cfg!(feature = "mic1-acquisition")
        && !cfg!(all(
            feature = "ble-gatt-freertos",
            feature = "ble-gatt-xip",
            not(feature = "ble-gatt-dle")
        ))
    {
        return Err("touchkey-feedback with MIC1 requires FreeRTOS Flash with short BLE packets");
    }
    if cfg!(all(
        feature = "ble-gatt-freertos",
        feature = "ble-gatt-dle",
        not(feature = "ble-gatt-xip")
    )) {
        return Err("touchkey-feedback with FreeRTOS long packets requires a Flash image");
    }
    Ok(())
}

fn link_probe(name: &str, script: &Path, in_sram: bool) {
    if in_sram {
        println!("cargo:rustc-link-arg-bin={name}=--defsym=__probe_in_sram=1");
    }
    println!("cargo:rustc-link-arg-bin={name}=-T{}", script.display());
    println!("cargo:rustc-link-arg-bin={name}=--nmagic");
}

fn build_freertos(manifest_dir: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FREERTOS_KERNEL_DIR");
    println!("cargo:rerun-if-env-changed=FREERTOS_CLANG");

    let config = manifest_dir.join("freertos");
    let runtime = manifest_dir.join("../../runtimes/freertos");
    println!(
        "cargo:rerun-if-changed={}",
        runtime.join("moteframe_freertos.h").display()
    );
    let kernel = freertos_kernel(manifest_dir)?;
    let include = kernel.join("include");
    let port = kernel.join("portable/GCC/ARM_CM33_NTZ/non_secure");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is missing")?);
    let clang = env::var_os("FREERTOS_CLANG").unwrap_or_else(|| "clang".into());
    let event_driven = env::var_os("CARGO_FEATURE_BLE_GATT_EVENT_DRIVEN").is_some();
    for input in [&config, &include, &port] {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    for source in [
        kernel.join("tasks.c"),
        kernel.join("list.c"),
        port.join("port.c"),
        port.join("portasm.c"),
        config.join("fr29_freertos.c"),
    ] {
        println!("cargo:rerun-if-changed={}", source.display());
        let object = out_dir
            .join(
                source
                    .file_name()
                    .ok_or("FreeRTOS source name is missing")?,
            )
            .with_extension("o");
        let mut command = Command::new(&clang);
        if cfg!(feature = "ble-signed-release") {
            command.arg("-DFR29_SIGNED_RELEASE=1");
        }
        if cfg!(feature = "ble-dual-role") {
            command.arg("-DFR29_DUAL_ROLE=1");
        }
        if cfg!(feature = "ble-gatt-ota-ab") {
            command.arg("-DFR29_OTA_AB_XIP=1");
        } else if cfg!(feature = "ble-gatt-ota") {
            command.arg("-DFR29_OTA_XIP=1");
        }
        if cfg!(feature = "fr8026d-maintenance") {
            command.arg("-DFR26_MAINTENANCE=1");
        }
        if cfg!(feature = "wearable-secure-probe") {
            command.arg("-DFR29_WEARABLE_SECURE=1");
        }
        if event_driven {
            command.arg("-DFR29_EVENT_DRIVEN=1");
            if env::var_os("CARGO_FEATURE_BLE_GATT_XIP").is_none() {
                command.arg("-DFR29_EVENT_SRAM=1");
                if cfg!(feature = "ble-gatt-dle") {
                    command.arg("-DFR29_DLE_SRAM=1");
                } else if cfg!(feature = "wearable-guest-probe") {
                    command.arg("-DFR29_WEARABLE_EVENT_SRAM=1");
                }
            }
        }
        let status = command
            .args([
                "--target=thumbv8m.main-none-eabi",
                "-mcpu=cortex-m33",
                "-mthumb",
                "-mfloat-abi=soft",
                "-std=c11",
                // Fit the event-driven SRAM image with the existing task stacks.
                if event_driven { "-Oz" } else { "-Os" },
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
            .arg(&include)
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
            return Err(format!("clang could not compile {}", source.display()).into());
        }
        println!("cargo:rustc-link-arg-bin={BLE_BIN}={}", object.display());
    }
    Ok(())
}

fn freertos_kernel(manifest_dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let kernel = env::var_os("FREERTOS_KERNEL_DIR").map_or_else(
        || manifest_dir.join("../../target/fr8029d-freertos/kernel"),
        PathBuf::from,
    );
    let revision = Command::new("git")
        .arg("-C")
        .arg(&kernel)
        .args(["rev-parse", "HEAD"])
        .output()?;
    if !revision.status.success()
        || String::from_utf8_lossy(&revision.stdout).trim() != FREERTOS_REVISION
    {
        return Err(format!(
            concat!(
                "FreeRTOS-Kernel V11.2.0 ({}) is required at {}. ",
                "Clone https://github.com/FreeRTOS/FreeRTOS-Kernel.git with ",
                "--depth 1 --branch V11.2.0 or set FREERTOS_KERNEL_DIR to the pinned checkout."
            ),
            FREERTOS_REVISION,
            kernel.display(),
        )
        .into());
    }
    Ok(kernel.canonicalize()?)
}

#[cfg(feature = "ble-gatt-ota-ab")]
#[path = "build/ota_identity.rs"]
mod ota_identity;
#[cfg(any(
    feature = "ble-gatt-ota",
    all(feature = "ble-gatt-ota-ab", not(feature = "ble-signed-release"))
))]
#[path = "src/ota_policy.rs"]
mod ota_policy;

#[cfg(feature = "ble-gatt-ota")]
fn pin_ota_image() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FR29_OTA_IMAGE");
    let path = std::fs::canonicalize(env::var("FR29_OTA_IMAGE")?)?;
    println!("cargo:rerun-if-changed={}", path.display());
    if !(36..=232 * 1024).contains(&std::fs::metadata(&path)?.len()) {
        return Err("FR29_OTA_IMAGE must be a layout-v1 raw application".into());
    }
    pin_manifest(&std::fs::read(path)?)?;
    Ok(())
}

#[cfg(feature = "ble-gatt-ota-ab")]
fn pin_ab_image(manifest_dir: &Path) -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=FR29_OTA_DEVICE_ID");
    println!("cargo:rerun-if-env-changed=FR29_OTA_AB_ELF");
    let device_id = env::var("FR29_OTA_DEVICE_ID")
        .ok()
        .and_then(|text| ota_identity::device_id(&text))
        .ok_or("FR29_OTA_DEVICE_ID requires 16 hex digits assigned to this board, excluding all zeros and all FF")?;
    println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_ota_ab=1");
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    #[cfg(not(feature = "ble-signed-release"))]
    let manifest = pin_linked_target(manifest_dir)?;
    #[cfg(feature = "ble-signed-release")]
    let manifest = {
        let _ = manifest_dir;
        provision_release(&out_dir)?
    };
    let freertos = cfg!(feature = "ble-gatt-freertos");
    let profile = [
        u8::from(cfg!(feature = "boot-slot-b")),
        u8::from(freertos),
        u8::from(cfg!(feature = "ble-gatt-dle")),
        u8::from(FIXED_1M),
    ];
    std::fs::write(
        out_dir.join("ota-address.bin"),
        ota_identity::random_address(device_id, &manifest, profile),
    )?;
    std::fs::write(
        out_dir.join("ota-advertising.bin"),
        ota_identity::advertisement(device_id, freertos),
    )?;
    Ok(())
}

#[cfg(all(feature = "ble-gatt-ota-ab", not(feature = "ble-signed-release")))]
fn pin_linked_target(manifest_dir: &Path) -> Result<[u8; 40], Box<dyn Error>> {
    let path = std::fs::canonicalize(env::var("FR29_OTA_AB_ELF")?)?;
    println!("cargo:rerun-if-changed={}", path.display());
    for name in ["pack_boot_v2.py", "pack_probe.py", "gatt_notify_memory.py"] {
        println!("cargo:rerun-if-changed=tools/{name}");
    }
    let target = if cfg!(feature = "boot-slot-a") {
        "b"
    } else {
        "a"
    };
    let output = Command::new("python3")
        .arg("-B")
        .arg(manifest_dir.join("tools/pack_boot_v2.py"))
        .args(["ota-payload", target])
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "expected an ELF linked for OTA target slot {target}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    pin_manifest(&output.stdout)
}

#[cfg(feature = "ble-signed-release")]
fn provision_release(out_dir: &Path) -> Result<[u8; 40], Box<dyn Error>> {
    use sha2::{Digest, Sha256};

    for name in [
        "FR29_RELEASE_PUBLIC_KEY",
        "FR29_RELEASE_CLASS",
        "FR29_RELEASE_SEQUENCE",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let key_path = std::fs::canonicalize(env::var("FR29_RELEASE_PUBLIC_KEY")?)?;
    println!("cargo:rerun-if-changed={}", key_path.display());
    let key = std::fs::read(key_path)?;
    if key.len() != 65 || key.first() != Some(&4) {
        return Err("FR29_RELEASE_PUBLIC_KEY must be an uncompressed SEC1 P-256 public key".into());
    }
    let class = ota_identity::decode_id::<16>(&env::var("FR29_RELEASE_CLASS")?)
        .ok_or("FR29_RELEASE_CLASS must contain 32 hex digits for a non-reserved class")?;
    let sequence = env::var("FR29_RELEASE_SEQUENCE")?.parse::<u32>()?;
    if sequence == 0 {
        return Err("FR29_RELEASE_SEQUENCE must be greater than zero".into());
    }
    std::fs::write(out_dir.join("release-key.sec1"), &key)?;
    std::fs::write(out_dir.join("release-class.bin"), class)?;
    std::fs::write(out_dir.join("release-sequence.bin"), sequence.to_le_bytes())?;
    println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_ota=1");
    println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_signed_release=1");
    println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_release_sequence={sequence}");
    for (index, word) in class.as_chunks::<4>().0.iter().enumerate() {
        let value = u32::from_le_bytes(*word);
        println!(
            "cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_release_class_{index}={value}"
        );
    }

    // Keep the signed reference separate from the pinned-digest probe's GATT identity.
    let mut hash = Sha256::new();
    hash.update(b"FR29 signed release");
    hash.update(class);
    hash.update(sequence.to_le_bytes());
    hash.update([u8::from(cfg!(feature = "ble-dual-role"))]);
    hash.update(&key);
    let mut address_domain = [0; 40];
    address_domain[..32].copy_from_slice(&hash.finalize());
    Ok(address_domain)
}

#[cfg(any(
    feature = "ble-gatt-ota",
    all(feature = "ble-gatt-ota-ab", not(feature = "ble-signed-release"))
))]
fn pin_manifest(data: &[u8]) -> Result<[u8; 40], Box<dyn Error>> {
    let policy = ota_policy::manifest(data).ok_or("unrepresentable image length")?;
    std::fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("ota-manifest.bin"),
        policy,
    )?;
    println!("cargo:rustc-link-arg-bin={BLE_BIN}=--defsym=__gatt_ota=1");
    Ok(policy)
}
