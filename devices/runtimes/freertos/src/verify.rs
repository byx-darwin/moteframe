//! Check the selected port and the bytes actually read, independent of index flags.
use super::{PORT, Result};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) const KERNEL: &str = "0adc196d4bd52a2d91102b525b0aafc1e14a2386";
pub(super) const BRIDGE: &str = "moteframe_freertos.h";

fn git_command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    // In particular, ignore the caller's repository, index, object store and config overrides.
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    // Cargo --frozen does not cover Git's partial-clone object lookup.
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "");
    cmd.args(["--no-optional-locks", "--no-replace-objects", "-C"])
        .arg(root);
    cmd
}

fn git<I, S>(root: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = git_command(root).args(args).output()?;
    if !output.status.success() {
        return Err("cannot verify FreeRTOS checkout".into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

pub(super) fn hashes(root: &Path, files: &[&Path]) -> Result<Vec<String>> {
    let args = ["hash-object", "--no-filters", "--"].map(OsStr::new);
    let output = git(
        root,
        args.into_iter().chain(files.iter().map(|p| p.as_os_str())),
    )?;
    let ids: Vec<_> = output.lines().map(str::to_owned).collect();
    if ids.len() != files.len()
        || ids
            .iter()
            .any(|s| s.len() != 40 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("invalid FreeRTOS input digest".into());
    }
    Ok(ids)
}

pub(super) fn file(path: &Path) -> Result<()> {
    if !path.is_file() || path.canonicalize()? != path {
        return Err("missing or redirected FreeRTOS input".into());
    }
    Ok(())
}

fn absent(path: &Path, message: &'static str) -> Result<()> {
    match path.symlink_metadata() {
        Ok(_) => Err(message.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn kernel(
    root: &Path,
    config: &Path,
    package: &Path,
) -> Result<BTreeMap<PathBuf, String>> {
    if !git(root, ["rev-parse", "--show-prefix"])?.trim().is_empty()
        || git(root, ["rev-parse", "HEAD"])?.trim() != KERNEL
    {
        return Err("FreeRTOS-Kernel V11.2.0 required".into());
    }
    if !git(
        root,
        [
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=matching",
        ],
    )?
    .is_empty()
    {
        return Err("dirty FreeRTOS checkout: use a clean V11.2.0 tree".into());
    }

    let freestanding = config.join("freestanding");
    for dir in [config, &freestanding] {
        absent(&dir.join(BRIDGE), "shadowed FreeRTOS bridge")?;
    }
    file(&package.join(BRIDGE))?;
    let tree = git(
        root,
        [
            "ls-tree", "-r", KERNEL, "--", "tasks.c", "list.c", "include", PORT,
        ],
    )?;
    let mut entries = BTreeMap::new();
    for line in tree.lines() {
        let (meta, path) = line.split_once('\t').ok_or("invalid FreeRTOS tree")?;
        let id = meta.split_whitespace().last().ok_or("missing blob ID")?;
        let input = root.join(path);
        file(&input)?;
        if input
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("h"))
        {
            let name = input.file_name().ok_or("invalid kernel header")?;
            for dir in [config, &freestanding, package] {
                absent(&dir.join(name), "shadowed FreeRTOS header")?;
            }
        }
        entries.insert(input, id.to_owned());
    }
    let paths: Vec<_> = entries.keys().map(PathBuf::as_path).collect();
    if paths.is_empty() || !hashes(root, &paths)?.iter().eq(entries.values()) {
        return Err("dirty FreeRTOS input bytes".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_subprocess_denies_fetch_even_after_environment_cleanup() {
        let cmd = git_command(Path::new("."));
        for (key, value) in [("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "")] {
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == key && v == Some(OsStr::new(value)))
            );
        }
    }
}
