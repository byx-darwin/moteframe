//! Match the signed application and supervisor before emitting first-board files.
use std::{
    fs::{self, File},
    io::Write as _,
    path::Path,
};

use fr8029dp_bringup::ab_layout::{
    APP_RELEASE_KEY_OFFSET, APP_UNIT_PROFILE_OFFSET, BOOT_RELEASE_KEY_OFFSET, IDENTITY_BYTES,
    IDENTITY_OFFSET, JOURNAL, LAYOUT_VERSION, LinkedIdentity, RELEASE_KEY_BYTES, SECTOR_BYTES,
    SUPERVISOR, Slot, UNIT_PROFILE_BYTES, UNIT_PROFILE_TAG, XIP_BASE, read_identity,
};
use fr8029dp_chip::radio::{Error as RadioError, RadioProfile, TRIM_BYTES};
use moteframe_ota::manifest;

use super::{JOURNAL_BYTES, PackError, journal_for_payload, pack, rom_image, u32_at};

pub(super) struct FirstBoard {
    boot: Vec<u8>,
    app: Vec<u8>,
    journal: [u8; JOURNAL_BYTES],
    slot: Slot,
    identity: LinkedIdentity,
    key_digest: String,
}

#[derive(Clone, Copy)]
pub(super) struct ProgramFile<'a> {
    pub(super) name: &'static str,
    pub(super) offset: u32,
    pub(super) bytes: &'a [u8],
}

impl FirstBoard {
    fn unit_profile(&self) -> Option<&[u8]> {
        let profile =
            &self.app[APP_UNIT_PROFILE_OFFSET..APP_UNIT_PROFILE_OFFSET + UNIT_PROFILE_BYTES];
        profile.starts_with(&UNIT_PROFILE_TAG).then_some(profile)
    }

    pub(super) fn verify_factory_trim(
        &self,
        capture: Option<&[u8]>,
    ) -> Result<Option<String>, String> {
        let Some(profile) = self.unit_profile() else {
            return if capture.is_some() {
                Err("application has no linked unit factory profile".into())
            } else {
                Ok(None)
            };
        };
        let capture =
            capture.ok_or("unit first-board checks require --factory-trim <OTP-capture>")?;
        let trim: &[u8; TRIM_BYTES] = capture
            .try_into()
            .map_err(|_| "factory trim capture must contain exactly 160 bytes")?;
        let timing = u32_at(profile, 4);
        RadioProfile::from_unit(timing, trim).map_err(|error| match error {
            RadioError::TrimChecksum => "factory trim CRC mismatch",
            _ => "unsupported factory calibration or board timing",
        })?;
        let metadata = manifest(trim).ok_or("invalid factory trim length")?;
        let digest = &metadata[8..];
        if digest != &profile[14..] {
            return Err("factory trim SHA-256 differs from the signed application profile".into());
        }
        Ok(Some(encode_hex(digest)))
    }

    pub(super) fn files(&self) -> [ProgramFile<'_>; 3] {
        [
            ProgramFile {
                name: "primary-boot.bin",
                offset: 0,
                bytes: &self.boot,
            },
            ProgramFile {
                name: "application.bin",
                offset: self.slot.range().start,
                bytes: &self.app,
            },
            ProgramFile {
                name: "initial-journal.bin",
                offset: JOURNAL[0].start,
                bytes: &self.journal,
            },
        ]
    }

    pub(super) fn receipt(&self) -> Result<String, PackError> {
        let profile = self.unit_profile();
        let version = if profile.is_some() { 2 } else { 1 };
        let mut receipt = format!(
            "FR8029DP first-board format {version}\nlayout\t{LAYOUT_VERSION}\nslot\t{:?}\n\
             runtime\t{:?}\nrole\t{:?}\nrelease\t{}\nrelease_public_key_sha256\t{}\n",
            self.slot,
            self.identity.runtime,
            self.identity.role,
            self.identity.release,
            self.key_digest,
        );
        if let Some(profile) = profile {
            receipt.push_str(&format!(
                "factory_trim_sha256\t{}\n",
                encode_hex(&profile[14..])
            ));
        }
        receipt.push_str("offset\tbytes\tsha256\tfile\n");
        for file in self.files() {
            receipt.push_str(&format!(
                "{:#07x}\t{}\t{}\t{}\n",
                file.offset,
                file.bytes.len(),
                sha256_hex(file.bytes)?,
                file.name
            ));
        }
        Ok(receipt)
    }

    pub(super) fn write(&self, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let receipt = self.receipt()?;
        // A new directory avoids modifying an earlier set. The manifest is
        // published last so a partial write does not produce a usable receipt.
        fs::create_dir(output)?;
        for file in self.files() {
            File::create_new(output.join(file.name))?.write_all(file.bytes)?;
        }
        let pending = output.join("manifest.part");
        File::create_new(&pending)?.write_all(receipt.as_bytes())?;
        fs::rename(pending, output.join("manifest.tsv"))?;
        Ok(())
    }
}

pub(super) fn sha256_hex(bytes: &[u8]) -> Result<String, PackError> {
    let pin = manifest(bytes).ok_or("invalid length for SHA-256 receipt")?;
    Ok(encode_hex(&pin[8..]))
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pad_for_erase(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(SECTOR_BYTES as usize), u8::MAX);
}

pub(super) fn first_board(
    boot_elf: &[u8],
    app_elf: &[u8],
    slot: Slot,
    proof: &[u8],
    key: &[u8],
) -> Result<FirstBoard, PackError> {
    if key.len() != RELEASE_KEY_BYTES {
        return Err("expected a 65-byte uncompressed SEC1 release public key");
    }
    let mut boot = rom_image(boot_elf)?;
    let (mut app, body) = pack(app_elf, slot)?;

    let boot_start = SUPERVISOR.start as usize;
    let boot_key_start = boot_start + BOOT_RELEASE_KEY_OFFSET;
    let boot_key_end = boot_key_start + RELEASE_KEY_BYTES;
    let reset = u32_at(&boot, boot_start + 4) & !1;
    if boot.get(boot_key_start..boot_key_end) != Some(key) || reset < XIP_BASE + boot_key_end as u32
    {
        return Err("supervisor's linked release key does not match the requested key");
    }
    if app.get(APP_RELEASE_KEY_OFFSET..APP_RELEASE_KEY_OFFSET + RELEASE_KEY_BYTES) != Some(key) {
        return Err("application's linked release key does not match the requested key");
    }
    let profile = &app[APP_UNIT_PROFILE_OFFSET..APP_UNIT_PROFILE_OFFSET + UNIT_PROFILE_BYTES];
    if profile.starts_with(&UNIT_PROFILE_TAG[..3]) && !profile.starts_with(&UNIT_PROFILE_TAG) {
        return Err("unsupported linked unit profile version");
    }

    let identity = read_identity(
        slot,
        &app[IDENTITY_OFFSET..IDENTITY_OFFSET + IDENTITY_BYTES],
    )
    .ok_or("invalid linked FR8029DP identity")?;
    let journal = journal_for_payload(&app, &body, slot, identity, proof, key)?;
    pad_for_erase(&mut boot);
    pad_for_erase(&mut app);
    Ok(FirstBoard {
        boot,
        app,
        journal,
        slot,
        identity,
        key_digest: sha256_hex(key)?,
    })
}
