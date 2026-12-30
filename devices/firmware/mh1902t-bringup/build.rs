//! Explicit, disjoint simulator and SDK reference links.
use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
    process::Command,
};

const KERNEL: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";

fn main() -> Result<(), Box<dyn Error>> {
    let script = match (
        env::var_os("CARGO_FEATURE_OFFLINE_MODEL"),
        env::var_os("CARGO_FEATURE_SDK_REFERENCE"),
        env::var_os("CARGO_FEATURE_SDK_REPLAY"),
    ) {
        (Some(_), None, None) => "model.x",
        (None, Some(_), None) | (None, None, Some(_)) => "reference.x",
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
        println!("cargo:rustc-link-arg=-T{}", overlay.display());
    }
    println!("cargo:rustc-link-arg=-T{}", root.join(script).display());
    println!("cargo:rustc-link-arg=--nmagic");
    if env::var_os("CARGO_FEATURE_FREERTOS").is_some() {
        build_kernel(&root)?;
    }
    Ok(())
}

fn build_kernel(root: &Path) -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    // Cargo treats a missing input as dirty. Intentionally never create this
    // marker: a restored checkout can preserve every mtime, including the index.
    // Only the FreeRTOS model pays for rechecking and compiling four C files.
    println!(
        "cargo:rerun-if-changed={}",
        out.join("always-check-freertos").display()
    );
    let kernel = PathBuf::from(
        env::var_os("FREERTOS_KERNEL_DIR")
            .ok_or("set FREERTOS_KERNEL_DIR to FreeRTOS-Kernel V11.2.0")?,
    )
    .canonicalize()?;
    let port = kernel.join("portable/GCC/ARM_CM3");
    let config = root.join("freertos");
    let bridge = root.join("../../runtimes/freertos");
    let freestanding = config.join("freestanding");
    verify_kernel(&kernel, &[&config, &bridge, &freestanding])?;
    let includes = [kernel.join("include"), port.clone(), config.clone(), bridge];
    let clang = env::var_os("FREERTOS_CLANG").unwrap_or_else(|| "clang".into());

    for source in [
        kernel.join("tasks.c"),
        kernel.join("list.c"),
        port.join("port.c"),
        config.join("heartbeat.c"),
    ] {
        let object = out
            .join(source.file_name().ok_or("missing source name")?)
            .with_extension("o");
        let mut cc = Command::new(&clang);
        if env::var_os("CARGO_FEATURE_SDK_REFERENCE").is_some()
            || env::var_os("CARGO_FEATURE_SDK_REPLAY").is_some()
        {
            cc.arg("-DMH1902T_REFERENCE");
        }
        for dir in &includes {
            cc.arg("-I").arg(dir);
        }
        if !cc
            .args([
                "--target=thumbv7m-none-eabi",
                "-mcpu=cortex-m3",
                "-mthumb",
                "-mfloat-abi=soft",
                "-std=c11",
                // Keep the stand-alone diagnostic image within two application
                // sectors without shrinking the RX ring or either task stack.
                if env::var_os("CARGO_FEATURE_UART1_RX_DIAG").is_some() {
                    "-Oz"
                } else {
                    "-Os"
                },
                "-ffreestanding",
                "-ffunction-sections",
                "-fdata-sections",
                "-fno-unwind-tables",
                "-fno-asynchronous-unwind-tables",
                "-Werror=implicit-function-declaration",
                "-isystem",
            ])
            .arg(&freestanding)
            .arg("-c")
            .arg(&source)
            .arg("-o")
            .arg(&object)
            .status()?
            .success()
        {
            return Err(format!("clang failed on {}", source.display()).into());
        }
        println!("cargo:rustc-link-arg={}", object.display());
    }
    Ok(())
}

fn verify_kernel(kernel: &Path, local_includes: &[&Path]) -> Result<(), Box<dyn Error>> {
    let git = |args: &[&str]| -> Result<Vec<u8>, Box<dyn Error>> {
        let output = Command::new("git")
            .args(["--no-optional-locks", "--no-replace-objects", "-C"])
            .arg(kernel)
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err("cannot verify FreeRTOS checkout".into());
        }
        Ok(output.stdout)
    };
    if String::from_utf8(git(&["rev-parse", "HEAD"])?)?.trim() != KERNEL {
        return Err("FreeRTOS-Kernel V11.2.0 required".into());
    }
    if !git(&[
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignored=matching",
    ])?
    .is_empty()
    {
        return Err("dirty FreeRTOS checkout: use a clean V11.2.0 tree".into());
    }

    // Check raw inputs as well, even if index flags or clean filters hide edits.
    let tree = String::from_utf8(git(&[
        "ls-tree",
        "-r",
        KERNEL,
        "--",
        "tasks.c",
        "list.c",
        "include",
        "portable/GCC/ARM_CM3",
    ])?)?;
    let mut paths = vec!["hash-object", "--no-filters", "--"];
    let mut expected = Vec::new();
    for line in tree.lines() {
        let (meta, path) = line.split_once('\t').ok_or("invalid FreeRTOS tree")?;
        expected.push(meta.split_whitespace().last().ok_or("missing blob ID")?);
        // Quoted includes search the including file's directory before -I.
        // Reject collisions even if the current compiler would pick the right one.
        if path.ends_with(".h") {
            let name = Path::new(path).file_name().ok_or("invalid kernel header")?;
            for dir in local_includes {
                let candidate = dir.join(name);
                if candidate.try_exists()? {
                    return Err(format!("shadowed FreeRTOS header: {}", candidate.display()).into());
                }
            }
        }
        paths.push(path);
    }
    if expected.is_empty() || !String::from_utf8(git(&paths)?)?.lines().eq(expected) {
        return Err("dirty FreeRTOS input bytes".into());
    }
    Ok(())
}
