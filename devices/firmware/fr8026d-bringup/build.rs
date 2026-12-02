use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

const KERNEL_REVISION: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";

#[path = "build/product_map.rs"]
mod product_map;

fn write_product_map() {
    use std::{fmt::Write as _, fs};
    println!("cargo:rerun-if-env-changed=FR26_PRODUCT_MAP");
    let path = PathBuf::from(
        env::var_os("FR26_PRODUCT_MAP")
            .expect("set FR26_PRODUCT_MAP to the explicit product board map"),
    );
    assert!(
        path.is_absolute(),
        "FR26_PRODUCT_MAP must be an absolute path"
    );
    println!("cargo:rerun-if-changed={}", path.display());
    let map = product_map::parse(&fs::read_to_string(path).expect("read FR26_PRODUCT_MAP"))
        .expect("valid FR26_PRODUCT_MAP");
    let mut src = String::new();
    writeln!(
        src,
        "pub const SLOT_RANGES: [Range<u32>; 2] = {:?};",
        map.slots
    )
    .unwrap();
    writeln!(
        src,
        "pub const JOURNAL_RANGES: [Range<u32>; 2] = {:?};",
        map.journal
    )
    .unwrap();
    for (name, r) in [
        ("MAINTENANCE", &map.maintenance),
        ("MANIFEST_AREA", &map.manifest),
        ("POWERED_SRAM", &map.powered_sram),
        ("APP_STACK", &map.stack),
    ] {
        writeln!(src, "pub const {name}: Range<u32> = {r:?};").unwrap();
    }
    writeln!(
        src,
        "pub const RESERVED: &[Range<u32>] = &{:?};",
        map.reserved
    )
    .unwrap();
    for (name, t) in [
        ("ERASE_US", map.erase_us),
        ("PROGRAM_US", map.program_us),
        ("SCAN_US", map.scan_us),
        ("JOURNAL_US", map.journal_us),
    ] {
        writeln!(src, "pub const {name}: u32 = {t};").unwrap();
    }
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("product_map.rs"),
        src,
    )
    .unwrap();
}

fn main() {
    if env::var_os("CARGO_FEATURE_PRODUCT_OTA").is_some() {
        write_product_map();
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("none") {
        return;
    }
    assert_eq!(env::var("TARGET").unwrap(), "thumbv8m.main-none-eabi");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let link = root.join("link.x");
    println!("cargo:rerun-if-changed={}", link.display());
    for bin in ["fr8026d-bare", "fr8026d-freertos"] {
        println!("cargo:rustc-link-arg-bin={bin}=-T{}", link.display());
        println!("cargo:rustc-link-arg-bin={bin}=--nmagic");
    }
    if env::var_os("CARGO_FEATURE_PRODUCT_OTA").is_some() {
        let boot_link = root.join("boot-link.x");
        println!("cargo:rerun-if-changed={}", boot_link.display());
        println!(
            "cargo:rustc-link-arg-bin=fr8026d-boot=-T{}",
            boot_link.display()
        );
        println!("cargo:rustc-link-arg-bin=fr8026d-boot=--nmagic");
    }
    if env::var_os("CARGO_FEATURE_FREERTOS").is_some() {
        build_kernel(&root);
    }
}

fn build_kernel(root: &Path) {
    println!("cargo:rerun-if-env-changed=FREERTOS_KERNEL_DIR");
    println!("cargo:rerun-if-env-changed=FREERTOS_CLANG");
    let kernel = PathBuf::from(
        env::var_os("FREERTOS_KERNEL_DIR")
            .expect("Set FREERTOS_KERNEL_DIR to the upstream FreeRTOS-Kernel V11.2.0 Git checkout"),
    )
    .canonicalize()
    .expect("FreeRTOS-Kernel checkout");
    let rev = Command::new("git")
        .arg("-C")
        .arg(&kernel)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("git rev-parse");
    assert!(
        rev.status.success() && String::from_utf8_lossy(&rev.stdout).trim() == KERNEL_REVISION,
        "FreeRTOS-Kernel V11.2.0 ({KERNEL_REVISION}) required"
    );

    let config = root.join("freertos");
    let runtime = root.join("../../runtimes/freertos");
    let includes = kernel.join("include");
    let port = kernel.join("portable/GCC/ARM_CM33_NTZ/non_secure");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let clang = env::var_os("FREERTOS_CLANG").unwrap_or_else(|| "clang".into());
    for dir in [&config, &runtime, &includes, &port] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    for source in [
        kernel.join("tasks.c"),
        kernel.join("list.c"),
        port.join("port.c"),
        port.join("portasm.c"),
        config.join("heartbeat.c"),
    ] {
        println!("cargo:rerun-if-changed={}", source.display());
        let object = out.join(source.file_name().unwrap()).with_extension("o");
        let status = Command::new(&clang)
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
            .status()
            .expect("run clang");
        assert!(status.success(), "clang failed for {}", source.display());
        println!(
            "cargo:rustc-link-arg-bin=fr8026d-freertos={}",
            object.display()
        );
    }
}
