//! Verify first-board provisioning and check which NOR bytes changed during OTA.
use std::{ffi::OsString, fs::File, io::Read, path::Path};

use fr8029dp_bringup::{
    ab_layout::{FLASH_BYTES, JOURNAL, RELEASE_KEY_BYTES, Slot, UpdateArea},
    ab_ota::{inspect_confirmed_release, inspect_rollback},
};
use fr8029dp_chip::radio::TRIM_BYTES;
use moteframe_ota::{Error, Medium, release::MANIFEST_BYTES};
use p256::ecdsa::VerifyingKey;

use super::provision_files::{FirstBoard, sha256_hex};

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Staged,
    Installed,
}

fn read_size(path: &Path, expected: usize, label: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|error| format!("cannot open {label}: {error}"))?;
    let mut bytes = Vec::with_capacity(expected);
    file.take(expected as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {label}: {error}"))?;
    if bytes.len() != expected {
        return Err(format!("{label} must contain exactly {expected} bytes"));
    }
    Ok(bytes)
}

fn compare(expected: &[u8], observed: &[u8], area: &str, start: usize) -> Result<(), String> {
    debug_assert_eq!(expected.len(), observed.len());
    if let Some(index) = expected.iter().zip(observed).position(|(a, b)| a != b) {
        return Err(format!(
            "{area} differs at flash offset {:#07x}",
            start + index
        ));
    }
    Ok(())
}

fn verify_files(bundle: &FirstBoard, directory: &Path) -> Result<(), String> {
    let receipt = bundle.receipt()?;
    let actual = read_size(
        &directory.join("manifest.tsv"),
        receipt.len(),
        "manifest.tsv",
    )?;
    if actual != receipt.as_bytes() {
        return Err("manifest.tsv does not match the verified first-board inputs".into());
    }
    for file in bundle.files() {
        let actual = read_size(&directory.join(file.name), file.bytes.len(), file.name)?;
        compare(file.bytes, &actual, file.name, file.offset as usize)?;
    }
    Ok(())
}

pub(super) fn verify_baseline(backup: &[u8]) -> Result<String, String> {
    if backup.len() != FLASH_BYTES as usize {
        return Err("backup must contain exactly 1048576 bytes".into());
    }
    let start = JOURNAL[0].start as usize;
    let journals = &backup[start..JOURNAL[1].end as usize];
    if let Some(index) = journals.iter().position(|&byte| byte != u8::MAX) {
        return Err(format!(
            "both initial journal sectors must be erased, found data at flash offset {:#07x}",
            start + index
        ));
    }
    Ok(sha256_hex(backup)?)
}

pub(super) fn verify_readback(
    bundle: &FirstBoard,
    backup: &[u8],
    backup_pin: &str,
    readback: &[u8],
    phase: Phase,
) -> Result<String, String> {
    if !verify_baseline(backup)?.eq_ignore_ascii_case(backup_pin) {
        return Err("backup SHA-256 does not match the preflight digest".into());
    }
    if readback.len() != FLASH_BYTES as usize {
        return Err("readback must contain exactly 1048576 bytes".into());
    }
    let mut files = bundle.files();
    files.sort_unstable_by_key(|file| file.offset);
    let mut compared = 0;
    for file in files {
        if matches!(phase, Phase::Staged) && file.offset == 0 {
            continue;
        }
        let start = file.offset as usize;
        let end = start + file.bytes.len();
        compare(
            &backup[compared..start],
            &readback[compared..start],
            "preserved NOR",
            compared,
        )?;
        compare(file.bytes, &readback[start..end], file.name, start)?;
        compared = end;
    }
    compare(
        &backup[compared..],
        &readback[compared..],
        "preserved NOR",
        compared,
    )?;
    Ok(sha256_hex(readback)?)
}

pub(super) fn check_first_board(
    bundle: &FirstBoard,
    directory: &Path,
    args: &[OsString],
) -> Result<String, String> {
    verify_files(bundle, directory)?;
    let (before, args) = args.split_first().ok_or("provide a full-chip backup")?;
    let (trim, args) = match args {
        [flag, path, rest @ ..] if flag == "--factory-trim" => (
            Some(read_size(
                Path::new(path),
                TRIM_BYTES,
                "factory trim capture",
            )?),
            rest,
        ),
        _ => (None, args),
    };
    let factory = bundle
        .verify_factory_trim(trim.as_deref())?
        .map_or_else(String::new, |digest| {
            format!("factory_trim_sha256={digest}\n")
        });
    let backup = read_size(Path::new(before), FLASH_BYTES as usize, "backup")?;
    match args {
        [] => Ok(format!(
            "preflight passed\nbackup_sha256={}\n{factory}",
            verify_baseline(&backup)?
        )),
        [mode, pin, after] => {
            let phase = match mode.to_str() {
                Some("staged") => Phase::Staged,
                Some("installed") => Phase::Installed,
                _ => return Err("select the staged or installed readback phase".into()),
            };
            let pin = pin.to_str().ok_or("backup SHA-256 must be hexadecimal")?;
            let readback = read_size(Path::new(after), FLASH_BYTES as usize, "readback")?;
            let digest = verify_readback(bundle, &backup, pin, &readback, phase)?;
            Ok(format!(
                "{} readback passed\nbackup_sha256={}\nreadback_sha256={}\n{factory}",
                mode.to_string_lossy(),
                pin.to_ascii_lowercase(),
                digest
            ))
        }
        _ => {
            Err("provide a backup and, for readback, the phase, backup SHA-256 and capture".into())
        }
    }
}

fn verify_ota_readback(
    running: Slot,
    backup: &[u8],
    backup_pin: &str,
    readback: &[u8],
) -> Result<String, String> {
    let flash_size = FLASH_BYTES as usize;
    if backup.len() != flash_size {
        return Err(format!("backup must contain exactly {flash_size} bytes"));
    }
    if readback.len() != flash_size {
        return Err(format!("readback must contain exactly {flash_size} bytes"));
    }
    if !sha256_hex(backup)?.eq_ignore_ascii_case(backup_pin) {
        return Err("backup SHA-256 does not match the recorded pre-OTA digest".into());
    }

    let target = UpdateArea::from_confirmed(running).slot().range();
    let mut writable = [target, JOURNAL[0].clone(), JOURNAL[1].clone()];
    writable.sort_unstable_by_key(|range| range.start);
    let mut start = 0;
    for range in writable {
        let end = range.start as usize;
        compare(
            &backup[start..end],
            &readback[start..end],
            "preserved NOR",
            start,
        )?;
        start = range.end as usize;
    }
    compare(&backup[start..], &readback[start..], "preserved NOR", start)?;
    Ok(sha256_hex(readback)?)
}

struct Capture<'a> {
    offset: u32,
    bytes: &'a [u8],
}

impl<'a> Capture<'a> {
    fn full(bytes: &'a [u8]) -> Self {
        Self { offset: 0, bytes }
    }
}

impl Medium for Capture<'_> {
    fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Error> {
        let start = address.checked_sub(self.offset).ok_or(Error::Media)? as usize;
        let source = self.bytes.get(start..).ok_or(Error::Media)?;
        bytes.copy_from_slice(source.get(..bytes.len()).ok_or(Error::Media)?);
        Ok(())
    }

    fn erase(&mut self, _address: u32) -> Result<(), Error> {
        Err(Error::Media)
    }

    fn program(&mut self, _address: u32, _value: &[u8]) -> Result<(), Error> {
        Err(Error::Media)
    }
}

fn read_key(path: &Path) -> Result<VerifyingKey, String> {
    let key = read_size(path, RELEASE_KEY_BYTES, "release public key")?;
    VerifyingKey::from_sec1_bytes(&key).map_err(|_| "invalid release public key".into())
}

fn verify_confirmation(
    running: Slot,
    backup: &[u8],
    readback: &[u8],
    expected: &Path,
    public_key: &Path,
) -> Result<Slot, String> {
    let expected = read_size(expected, MANIFEST_BYTES, "expected manifest")?;
    let key = read_key(public_key)?;
    let (original, _) = inspect_confirmed_release(&mut Capture::full(backup), &key)
        .map_err(|error| format!("pre-OTA confirmed release could not be verified: {error:?}"))?;
    if original != running {
        return Err(format!(
            "pre-OTA confirmed slot is {original:?}, expected {running:?}"
        ));
    }
    let (confirmed, manifest) = inspect_confirmed_release(&mut Capture::full(readback), &key)
        .map_err(|error| format!("post-OTA confirmed release could not be verified: {error:?}"))?;
    if manifest.as_slice() != expected {
        return Err("post-OTA confirmed release does not match the expected manifest".into());
    }
    Ok(confirmed)
}

fn verify_rollback_capture(
    running: Slot,
    backup: &[u8],
    readback: &[u8],
    trial_journal: &Path,
    trial_manifest: &Path,
    public_key: &Path,
) -> Result<String, String> {
    let offset = JOURNAL[0].start;
    let journal_bytes = (JOURNAL[1].end - offset) as usize;
    let attempted = read_size(trial_journal, journal_bytes, "trial journal")?;
    let manifest = read_size(trial_manifest, MANIFEST_BYTES, "trial manifest")?;
    let manifest = manifest
        .as_slice()
        .try_into()
        .map_err(|_| "invalid trial manifest")?;
    let key = read_key(public_key)?;
    inspect_rollback(
        &mut Capture::full(backup),
        &mut Capture {
            offset,
            bytes: &attempted,
        },
        &mut Capture::full(readback),
        running,
        manifest,
        &key,
    )
    .map_err(|error| format!("could not verify signed attempt and rollback: {error:?}"))?;
    Ok(sha256_hex(&attempted)?)
}

pub(super) fn check_ota_readback(
    running: Slot,
    backup: &Path,
    pin: &std::ffi::OsStr,
    readback: &Path,
    args: &[OsString],
) -> Result<String, String> {
    let pin = pin.to_str().ok_or("backup SHA-256 must be hexadecimal")?;
    let backup = read_size(backup, FLASH_BYTES as usize, "backup")?;
    let readback = read_size(readback, FLASH_BYTES as usize, "readback")?;
    let digest = verify_ota_readback(running, &backup, pin, &readback)?;
    let confirmation = match args {
        [] => String::new(),
        [flag, manifest, key] if flag == "--confirmed" => {
            let confirmed = verify_confirmation(
                running,
                &backup,
                &readback,
                Path::new(manifest),
                Path::new(key),
            )?;
            format!("confirmed_slot={confirmed:?}\n")
        }
        [flag, attempted, manifest, key] if flag == "--rolled-back" => {
            let attempted_digest = verify_rollback_capture(
                running,
                &backup,
                &readback,
                Path::new(attempted),
                Path::new(manifest),
                Path::new(key),
            )?;
            let trial = running.other();
            format!(
                "attempted_slot={trial:?}\ntrial_journal_sha256={attempted_digest}\nconfirmed_slot={running:?}\n"
            )
        }
        _ => return Err("expected --confirmed <firmware.manifest> <public-key.sec1> or --rolled-back <trial-journal> <trial.manifest> <public-key.sec1>".into()),
    };
    let target = UpdateArea::from_confirmed(running).slot();
    Ok(format!(
        "OTA preserved-region check passed\noriginal_slot={running:?}\nwritable_slot={target:?}\nbackup_sha256={}\nreadback_sha256={digest}\n{confirmation}",
        pin.to_ascii_lowercase(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr8029dp_bringup::ab_layout::{CONFIG, FLASH_ENV, ROM, SUPERVISOR};

    #[test]
    fn ota_preserves_every_byte_outside_the_candidate_and_journal() {
        let backup = vec![0xa5; FLASH_BYTES as usize];
        let pin = sha256_hex(&backup).unwrap();

        for running in [Slot::A, Slot::B] {
            let candidate = running.other().range();
            let mut readback = backup.clone();
            for range in [candidate.clone(), JOURNAL[0].clone(), JOURNAL[1].clone()] {
                readback[range.start as usize] ^= 1;
                readback[range.end as usize - 1] ^= 1;
            }
            assert_eq!(
                verify_ota_readback(running, &backup, &pin, &readback).unwrap(),
                sha256_hex(&readback).unwrap()
            );
            assert_eq!(
                verify_ota_readback(running, &backup, &pin, &backup).unwrap(),
                pin
            );
            for offset in [
                ROM.start,
                SUPERVISOR.start,
                running.range().start,
                running.range().end - 1,
                FLASH_ENV.start,
                CONFIG[0].start,
                CONFIG[1].end - 1,
                candidate.start - 1,
                candidate.end,
                JOURNAL[0].start - 1,
                JOURNAL[1].end,
                FLASH_BYTES - 1,
            ] {
                readback[offset as usize] ^= 1;
                let error = verify_ota_readback(running, &backup, &pin, &readback).unwrap_err();
                assert!(error.contains(&format!("{offset:#07x}")), "{error}");
                readback[offset as usize] ^= 1;
            }
        }
    }

    #[test]
    fn ota_readback_requires_full_captures_and_the_original_digest() {
        let backup = vec![0x5a; FLASH_BYTES as usize];
        let pin = sha256_hex(&backup).unwrap();
        let mut oversized = backup.clone();
        oversized.push(0);

        assert!(
            verify_ota_readback(Slot::A, &backup[..backup.len() - 1], &pin, &backup)
                .unwrap_err()
                .contains("backup must contain exactly")
        );
        assert!(
            verify_ota_readback(Slot::A, &backup, &pin, &oversized)
                .unwrap_err()
                .contains("readback must contain exactly")
        );
        assert!(
            verify_ota_readback(Slot::A, &backup, &"0".repeat(64), &backup)
                .unwrap_err()
                .contains("backup SHA-256")
        );
    }
}
