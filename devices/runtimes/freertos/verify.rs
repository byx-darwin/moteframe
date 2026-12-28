//! Host build-script check shared by the three FR targets. No target code.
use std::{error::Error, path::Path, process::Command};

const KERNEL: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";

pub fn kernel(kernel: &Path, root: &Path) -> Result<(), Box<dyn Error>> {
    let config = root.join("freertos");
    let runtime = root.join("../../runtimes/freertos");
    let freestanding = config.join("freestanding");
    // Quoted includes start in the calling C file's directory. Require one
    // shared bridge, before checking for collisions with upstream headers.
    let bridge = "moteframe_freertos.h";
    let shared = runtime.join(bridge);
    if config.join(bridge).try_exists()? || !shared.is_file() || shared.is_symlink() {
        return Err("missing, redirected or shadowed FreeRTOS bridge".into());
    }
    let local_includes = [&config, &freestanding, &runtime];
    // Cargo freshness alone cannot detect a changed checkout with restored mtimes.
    // This absent input forces a fresh check only for builds that use the kernel.
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    println!(
        "cargo:rerun-if-changed={}",
        out.join("verify-external-checkout.always").display()
    );
    let git = |args: &[&str]| -> Result<Vec<u8>, Box<dyn Error>> {
        let output = Command::new("git")
            .args(["--no-optional-locks", "--no-replace-objects", "-C"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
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
        "portable/GCC/ARM_CM33_NTZ/non_secure",
    ])?)?;
    let mut paths = vec!["hash-object", "--no-filters", "--"];
    let mut expected = Vec::new();
    for line in tree.lines() {
        let (meta, path) = line.split_once('\t').ok_or("invalid FreeRTOS tree")?;
        let input = kernel.join(path);
        if !input.is_file() || input.canonicalize()? != input {
            return Err("missing or redirected FreeRTOS input".into());
        }
        expected.push(meta.split_whitespace().last().ok_or("missing blob ID")?);
        // Quoted includes search the including file's directory before -I.
        // Reject collisions even if the current compiler would pick the right one.
        if input
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("h"))
        {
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
