//! Host-only, offline MH1902T kernel builder. Call from the final binary's build script.
#![forbid(unsafe_code)]

mod verify;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use verify::{BRIDGE, KERNEL};

const TARGET: &str = "thumbv7m-none-eabi";
const PORT: &str = "portable/GCC/ARM_CM3";
const FLAGS: &[&str] = &[
    "--target=thumbv7m-none-eabi",
    "-mcpu=cortex-m3",
    "-mthumb",
    "-mfloat-abi=soft",
    "-std=c11",
    "-ffreestanding",
    "-ffunction-sections",
    "-fdata-sections",
    "-fno-unwind-tables",
    "-fno-asynchronous-unwind-tables",
    "-Werror=implicit-function-declaration",
    "-nostdinc",
];
static CLAIMED: OnceLock<fs::File> = OnceLock::new();
type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Select the firmware-owned clock and size policy, never the kernel port.
#[derive(Clone, Copy, Debug)]
pub enum Profile {
    /// Fixed-clock offline model.
    Model,
    /// Firmware supplies the core clock.
    Reference,
    /// Reference clock with extra size optimization.
    CompactReference,
}

impl Profile {
    fn flags(self) -> &'static [&'static str] {
        match self {
            Self::Model => &["-Os"],
            Self::Reference => &["-Os", "-DMH1902T_REFERENCE"],
            Self::CompactReference => &["-Oz", "-DMH1902T_REFERENCE"],
        }
    }
}

fn directory(path: &Path) -> Result<PathBuf> {
    if !path.is_dir() || path.is_symlink() {
        return Err("missing or redirected FreeRTOS input".into());
    }
    Ok(path.canonicalize()?)
}

fn compiler(clang: &OsString) -> Command {
    let mut cmd = Command::new(clang);
    for key in [
        "CPATH",
        "C_INCLUDE_PATH",
        "CPLUS_INCLUDE_PATH",
        "OBJC_INCLUDE_PATH",
        "CCC_OVERRIDE_OPTIONS",
        "DEPENDENCIES_OUTPUT",
        "SUNPRO_DEPENDENCIES",
    ] {
        cmd.env_remove(key);
    }
    cmd.arg("--no-default-config");
    cmd
}

fn query(clang: &OsString, option: &str) -> Result<String> {
    let output = compiler(clang).arg(option).output()?;
    if !output.status.success() {
        return Err("cannot identify FreeRTOS Clang toolchain".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

// Parse the single rule emitted by Clang -MD, including system headers.
// Paths are absolute. Fail closed on unsupported make syntax.
fn dependencies(rule: &str) -> Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    let body = rule
        .strip_prefix("mf:")
        .ok_or("missing FreeRTOS dependency rule")?;
    let mut token = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\n') => (),
                Some(c @ (' ' | '\t' | '#' | '\\')) => token.push(c),
                _ => return Err("invalid FreeRTOS dependency escape".into()),
            },
            '$' if chars.next() == Some('$') => token.push('$'),
            '$' => return Err("invalid FreeRTOS dependency variable".into()),
            c if c.is_ascii_whitespace() => {
                if !token.is_empty() {
                    paths.insert(PathBuf::from(std::mem::take(&mut token)));
                }
            }
            _ => token.push(c),
        }
    }
    if !token.is_empty() {
        paths.insert(PathBuf::from(token));
    }
    Ok(paths)
}

struct Build {
    kernel: PathBuf,
    config: PathBuf,
    out: PathBuf,
    builtins: PathBuf,
    clang: OsString,
    profile: Profile,
    inputs: BTreeMap<PathBuf, String>,
}

impl Build {
    fn compile(
        &self,
        source: &Path,
        output: &str,
        used: &mut BTreeSet<PathBuf>,
    ) -> Result<PathBuf> {
        let obj = self.out.join(output);
        let dep = obj.with_extension("d");
        let mut cc = compiler(&self.clang);
        for dir in [
            self.kernel.join("include"),
            self.kernel.join(PORT),
            self.config.clone(),
            self.out.clone(),
        ] {
            cc.arg("-I").arg(dir);
        }
        let result = cc
            .args(FLAGS)
            .args(self.profile.flags())
            .arg("-isystem")
            .arg(self.config.join("freestanding"))
            .arg("-isystem")
            .arg(&self.builtins)
            .args(["-MD", "-MT", "mf", "-MF"])
            .arg(&dep)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&obj)
            .output()?;
        if !result.status.success() {
            return Err(format!("Clang failed building {output}").into());
        }
        verify::file(&obj)?;
        verify::file(&dep)?;
        let paths = dependencies(&fs::read_to_string(dep)?)?;
        if !paths.contains(source) {
            return Err("missing FreeRTOS compilation input".into());
        }
        for path in paths {
            verify::file(&path)?;
            if path != source
                && (path.extension().is_none_or(|ext| ext != "h")
                    || !(self.inputs.contains_key(&path) || path.starts_with(&self.builtins)))
            {
                return Err("unexpected FreeRTOS compilation input".into());
            }
            used.insert(path);
        }
        Ok(obj)
    }

    fn record(&self, binary: &str, used: &BTreeSet<PathBuf>, version: &str) -> Result<String> {
        let flags = [FLAGS, self.profile.flags()].concat().join(" ");
        let mut record = format!(
            "format=1\nbinary={binary}\nkernel={KERNEL}\nport={PORT}\nclang={version}\nflags={flags}\n"
        );
        let paths: Vec<_> = used.iter().map(PathBuf::as_path).collect();
        let mut lines = BTreeMap::new();
        for (path, id) in paths.iter().zip(verify::hashes(&self.kernel, &paths)?) {
            if self
                .inputs
                .get(*path)
                .is_some_and(|expected| *expected != id)
            {
                return Err("FreeRTOS input changed during build".into());
            }
            let (kind, file) = [
                ("kernel", &self.kernel),
                ("firmware", &self.config),
                ("bridge", &self.out),
                ("clang", &self.builtins),
            ]
            .into_iter()
            .find_map(|(kind, dir)| path.strip_prefix(dir).ok().map(|p| (kind, p)))
            .ok_or("unknown FreeRTOS input")?;
            let name = file.to_str().ok_or("invalid FreeRTOS input name")?;
            if name.contains(['\n', '\r']) {
                return Err("invalid FreeRTOS input name".into());
            }
            lines.insert(format!("{kind}/{name}"), id);
        }
        for required in [
            "kernel/include/FreeRTOS.h",
            "kernel/portable/GCC/ARM_CM3/portmacro.h",
            "firmware/FreeRTOSConfig.h",
            "bridge/moteframe_freertos.h",
        ] {
            if !lines.contains_key(required) {
                return Err("missing required FreeRTOS header".into());
            }
        }
        for (file, id) in lines {
            use std::fmt::Write;
            writeln!(record, "blob {id} {file}")?;
        }
        Ok(record)
    }
}

// Distinct path or version dependencies do not share Rust statics. Hold an
// exclusive file lock until build.rs exits, before touching any shared outputs.
fn claim(out: &Path) -> Result<()> {
    const DUPLICATE: &str = "duplicate FreeRTOS kernel owner";
    if CLAIMED.get().is_some() {
        return Err(DUPLICATE.into());
    }
    let path = out.join("moteframe-freertos.lock");
    if path.is_symlink() {
        return Err("redirected FreeRTOS output".into());
    }
    let lock = fs::File::options().create(true).append(true).open(path)?;
    match lock.try_lock() {
        Ok(()) => CLAIMED.set(lock).map_err(|_| DUPLICATE.into()),
        Err(fs::TryLockError::WouldBlock) => Err(DUPLICATE.into()),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

// Invalidate the previous input record before validation. Never follow output
// links or truncate files with other hard links when reusing a Cargo target.
fn prepare_output() -> Result<PathBuf> {
    let out = directory(Path::new(&env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?))?;
    claim(&out)?;
    // Missing by construction, even if the caller restores the index and all mtimes.
    println!(
        "cargo:rerun-if-changed={}",
        out.join("always-check-freertos").display()
    );
    let dir = out.join("moteframe-freertos");
    fs::create_dir_all(&dir)?;
    let dir = directory(&dir)?;
    for name in [
        "inputs.txt",
        BRIDGE,
        "tasks.o",
        "tasks.d",
        "list.o",
        "list.d",
        "port.o",
        "port.d",
        "adapter.o",
        "adapter.d",
    ] {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => fs::remove_file(path)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err("redirected FreeRTOS output".into()),
        }
    }
    Ok(dir)
}

/// Compile one static-task adapter and the pinned V11.2.0 Cortex-M3 kernel.
/// The adapter's directory supplies FreeRTOSConfig.h and freestanding/{stdlib,string}.h.
/// Use an optional build dependency. Bare builds must not call this function.
///
/// # Errors
/// Rejects duplicate calls, wrong target or kernel, unexpected inputs and build failures.
/// No object link arguments are emitted until all compilation inputs are verified.
pub fn build_mh1902t(binary: &str, adapter: &Path, profile: Profile) -> Result<()> {
    if env::var("TARGET")? != TARGET
        || binary.is_empty()
        || !binary
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("invalid MH1902T target or binary".into());
    }
    let out = prepare_output()?;
    let kernel = directory(Path::new(
        &env::var_os("FREERTOS_KERNEL_DIR")
            .ok_or("set FREERTOS_KERNEL_DIR to FreeRTOS-Kernel V11.2.0")?,
    ))?;
    let package = directory(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let config = directory(
        adapter
            .parent()
            .ok_or("missing FreeRTOS adapter directory")?,
    )?;
    let adapter = config.join(adapter.file_name().ok_or("missing FreeRTOS adapter")?);
    if adapter.extension().is_none_or(|ext| ext != "c") {
        return Err("invalid FreeRTOS adapter".into());
    }
    let mut inputs = verify::kernel(&kernel, &config, &package)?;
    let clang = env::var_os("FREERTOS_CLANG").unwrap_or_else(|| "clang".into());
    let builtins = directory(&Path::new(&query(&clang, "-print-resource-dir")?).join("include"))?;
    let version = query(&clang, "-dumpversion")?;
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err("invalid FreeRTOS compiler version".into());
    }
    let bridge = out.join(BRIDGE);
    fs::copy(package.join(BRIDGE), &bridge)?;
    let local = [
        &adapter,
        &config.join("FreeRTOSConfig.h"),
        &config.join("freestanding/stdlib.h"),
        &config.join("freestanding/string.h"),
        &bridge,
    ];
    for file in local {
        verify::file(file)?;
    }
    let ids = verify::hashes(&kernel, &local.map(PathBuf::as_path))?;
    inputs.extend(local.into_iter().cloned().zip(ids));
    let build = Build {
        kernel,
        config,
        out,
        builtins,
        clang,
        profile,
        inputs,
    };
    let mut used = BTreeSet::new();
    let mut objects = Vec::new();
    for (source, name) in [
        (build.kernel.join("tasks.c"), "tasks.o"),
        (build.kernel.join("list.c"), "list.o"),
        (build.kernel.join(PORT).join("port.c"), "port.o"),
        (adapter, "adapter.o"),
    ] {
        objects.push(build.compile(&source, name, &mut used)?);
    }
    fs::write(
        build.out.join("inputs.txt"),
        build.record(binary, &used, &version)?,
    )?;
    for object in objects {
        println!("cargo:rustc-link-arg-bin={binary}={}", object.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clang_dependencies_preserve_escaped_paths() -> Result<()> {
        let inputs =
            dependencies("mf: /a\\ b/header.h \\\n /b/$$id.h /a\\ b/header.h /c/file\\#.h\n")?;
        assert_eq!(
            inputs,
            ["/a b/header.h", "/b/$id.h", "/c/file#.h"]
                .map(PathBuf::from)
                .into()
        );
        for bad in ["x: path", "mf: /a\\", "mf: /a$var"] {
            assert!(dependencies(bad).is_err());
        }
        Ok(())
    }
}
