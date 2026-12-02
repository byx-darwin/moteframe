//! Validate the explicit private device fixture before rustc reads it.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[allow(
    clippy::verbose_bit_mask,
    reason = "Express POSIX group and other permission bits in octal"
)]
pub(crate) fn validate(path: &Path, out: &Path, repository: &Path) -> io::Result<PathBuf> {
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
    let path = path.canonicalize()?;
    let repo = repository.canonicalize()?;
    let out = out.canonicalize()?;
    if path.starts_with(&repo) || out.starts_with(&repo) {
        return Err(invalid(
            "device fixture and target directory must be outside the repository",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata()?.permissions().mode() & 0o077 != 0
            || !out.ancestors().any(|dir| {
                dir.metadata()
                    .is_ok_and(|m| m.permissions().mode() & 0o077 == 0)
            })
        {
            return Err(invalid(
                "use a private fixture file and a private target directory",
            ));
        }
    }
    if !path.is_file() || path.metadata()?.len() != 38 {
        return Err(invalid(
            "expected device identity, device root and upgrade installation",
        ));
    }
    let bytes = fs::read(&path)?;
    if bytes.len() != 38
        || [&bytes[..6], &bytes[6..22], &bytes[22..]]
            .iter()
            .any(|field| field.iter().all(|&b| b == 0) || field.iter().all(|&b| b == 0xff))
    {
        return Err(invalid("invalid device fixture fields"));
    }
    if path.to_str().is_none_or(|p| p.contains(['\r', '\n'])) {
        return Err(invalid("unsupported credential path"));
    }
    Ok(path)
}
