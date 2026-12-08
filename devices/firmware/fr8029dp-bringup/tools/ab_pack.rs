//! Inspect and extract FR8029DP A/B qualification, OTA and initial provisioning files.
#[path = "ab_pack/provision_files.rs"]
mod provision_files;
#[path = "ab_pack/readback.rs"]
mod readback;

use std::{
    env, fs,
    io::{self, Write},
    ops::Range,
    path::{Path, PathBuf},
};

use fr8029dp_bringup::{
    ab_layout::{
        APP_RELEASE_KEY_OFFSET, CLASS, IDENTITY_BYTES, IDENTITY_OFFSET, JOURNAL, LAYOUT_VERSION,
        LinkedIdentity, PAGE_BYTES, RELEASE_KEY_BYTES, Role, Runtime, SECTOR_BYTES, SUPERVISOR,
        SUPERVISOR_IDENTITY, Slot, XIP_BASE, read_identity, validate_vectors,
    },
    ab_ota::{BootTarget, provision, select_boot},
};
use moteframe_ota::{
    Error, Medium, crc_update, manifest,
    release::{
        ENVELOPE_BYTES, Envelope, MANIFEST_BYTES, ReleaseManifest, Role as SignedRole,
        Runtime as SignedRuntime, Target,
    },
};
use p256::ecdsa::VerifyingKey;
use provision_files::first_board;

const HEADER: usize = 52;
const PROGRAM: usize = 32;
const SRAM_START: u32 = 0x2000_2000;
const SRAM_END: u32 = 0x2001_8000;
const BOOT_STACK_BOTTOM: u32 = 0x2000_4000;
const BOOT_STACK_TOP: u32 = 0x2000_8000;
const JOURNAL_BYTES: usize = SECTOR_BYTES as usize;

type PackError = &'static str;

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

#[derive(Clone, Copy)]
struct Load {
    file: usize,
    vaddr: u32,
    lma: u32,
    size: u32,
    memory: u32,
    flags: u32,
}

impl Load {
    fn parse(record: &[u8; PROGRAM]) -> Self {
        Self {
            file: u32_at(record, 4) as usize,
            vaddr: u32_at(record, 8),
            lma: u32_at(record, 12),
            size: u32_at(record, 16),
            memory: u32_at(record, 20),
            flags: u32_at(record, 24),
        }
    }

    fn bytes(self, elf: &[u8]) -> Result<&[u8], PackError> {
        let end = self
            .file
            .checked_add(self.size as usize)
            .ok_or("invalid ELF segment")?;
        elf.get(self.file..end).ok_or("truncated ELF segment")
    }

    fn check_ram(self, lowest: u32) -> Result<u32, PackError> {
        let end = self
            .vaddr
            .checked_add(self.memory)
            .ok_or("invalid SRAM range")?;
        if self.flags != 6 || self.memory < self.size || self.vaddr < lowest || end > SRAM_END {
            return Err("invalid SRAM load segment");
        }
        Ok(end)
    }
}

fn load_segments(elf: &[u8]) -> Result<(u32, impl Iterator<Item = Load> + '_), PackError> {
    if elf.len() < HEADER
        || elf[..7] != *b"\x7fELF\x01\x01\x01"
        || u16_at(elf, 16) != 2
        || u16_at(elf, 18) != 40
        || u32_at(elf, 20) != 1
        || usize::from(u16_at(elf, 40)) != HEADER
        || usize::from(u16_at(elf, 42)) != PROGRAM
    {
        return Err("expected a little-endian ELF32 ARM executable");
    }
    let offset = u32_at(elf, 28) as usize;
    let count = usize::from(u16_at(elf, 44));
    let end = offset
        .checked_add(count * PROGRAM)
        .ok_or("invalid ELF program table")?;
    if offset < HEADER {
        return Err("invalid ELF program table");
    }
    let table = elf.get(offset..end).ok_or("truncated ELF program table")?;
    let loads = table
        .as_chunks::<PROGRAM>()
        .0
        .iter()
        .filter(|&record| u32_at(record, 0) == 1)
        .map(Load::parse);
    Ok((u32_at(elf, 24), loads))
}

fn pack(elf: &[u8], slot: Slot) -> Result<(Vec<u8>, [u8; MANIFEST_BYTES]), PackError> {
    let (entry, mut loads) = load_segments(elf)?;
    let code = loads.next().ok_or("missing code")?;
    let origin = slot.xip_start();
    if (code.vaddr, code.lma, code.flags) != (origin, origin, 5)
        || code.size != code.memory
        || !slot.fits(code.size)
    {
        return Err("code is linked for a different slot or exceeds its bounds");
    }
    let bytes = code.bytes(elf)?;
    let reset = u32_at(bytes, 4);
    if reset != entry || !validate_vectors(slot, code.size, bytes) {
        return Err("invalid linked application's vectors");
    }
    let identity = read_identity(
        slot,
        &bytes[IDENTITY_OFFSET..IDENTITY_OFFSET + IDENTITY_BYTES],
    )
    .ok_or("missing or incompatible FR8029DP identity")?;
    let mut payload = bytes.to_vec();
    let mut ram = SRAM_START;
    let mut bss = false;
    let mut initialized = false;
    for load in loads {
        ram = load.check_ram(ram)?;
        if ram > u32_at(bytes, 0) {
            return Err("SRAM data extends beyond the initial stack pointer");
        }
        if load.size == 0 {
            if bss || load.memory == 0 || load.vaddr != load.lma {
                return Err("invalid zero-initialized SRAM load");
            }
            bss = true;
            continue;
        }
        if bss
            || initialized
            || load.lma != origin + code.size
            || load.memory != load.size
            || !code
                .size
                .checked_add(load.size)
                .is_some_and(|end| slot.fits(end))
        {
            return Err("invalid or out-of-slot SRAM initializer");
        }
        payload.extend_from_slice(load.bytes(elf)?);
        initialized = true;
    }
    let runtime = match identity.runtime {
        Runtime::BareMetal => SignedRuntime::BareMetal,
        Runtime::FreeRtos => SignedRuntime::FreeRtos,
    };
    let role = match identity.role {
        Role::Peripheral => SignedRole::Peripheral,
        Role::Dual => SignedRole::DualRole,
    };
    let target = Target {
        class: CLASS,
        layout: LAYOUT_VERSION,
        runtime,
        role,
        slot: slot as u8,
    };
    let image = manifest(&payload).ok_or("invalid image length")?;
    let metadata = ReleaseManifest::new(target, identity.release, image)
        .map_err(|_| "invalid signing metadata")?;
    Ok((payload, metadata.encode()))
}

fn ota_candidate(
    elf: &[u8],
    slot: Slot,
    expected: LinkedIdentity,
    key: &[u8],
) -> Result<(Vec<u8>, [u8; MANIFEST_BYTES]), PackError> {
    let (payload, body) = pack(elf, slot)?;
    let identity = read_identity(slot, &payload[IDENTITY_OFFSET..][..IDENTITY_BYTES])
        .ok_or("invalid linked FR8029DP identity")?;
    if identity.runtime != expected.runtime {
        return Err("linked application uses a different runtime");
    }
    if identity.role != expected.role {
        return Err("linked application uses a different BLE role");
    }
    if identity.release != expected.release {
        return Err("linked application uses a different release sequence");
    }
    if key.len() != RELEASE_KEY_BYTES || key[0] != 4 || VerifyingKey::from_sec1_bytes(key).is_err()
    {
        return Err("expected a valid 65-byte uncompressed SEC1 release public key");
    }
    if payload.get(APP_RELEASE_KEY_OFFSET..APP_RELEASE_KEY_OFFSET + RELEASE_KEY_BYTES) != Some(key)
    {
        return Err("application is missing the requested linked OTA release key");
    }
    Ok((payload, body))
}

fn rom_image(elf: &[u8]) -> Result<Vec<u8>, PackError> {
    let (entry, mut loads) = load_segments(elf)?;
    let code = loads.next().ok_or("missing supervisor code segment")?;
    let origin = XIP_BASE + SUPERVISOR.start;
    let capacity = SUPERVISOR.end - SUPERVISOR.start;
    let identity_end = IDENTITY_OFFSET + SUPERVISOR_IDENTITY.len();
    let code_min = identity_end as u32 + 2;
    if (code.vaddr, code.lma, code.flags) != (origin, origin, 5)
        || code.size != code.memory
        || !(code_min..=capacity).contains(&code.size)
        || !code.size.is_multiple_of(4)
    {
        return Err("supervisor code is outside the reference start and size limits");
    }
    let bytes = code.bytes(elf)?;
    let reset = u32_at(bytes, 4);
    if bytes[IDENTITY_OFFSET..identity_end] != SUPERVISOR_IDENTITY
        || u32_at(bytes, 0) != BOOT_STACK_TOP
        || reset != entry
        || reset & 1 == 0
        || !(origin + identity_end as u32..=origin + code.size - 2).contains(&(reset & !1))
    {
        return Err("invalid FR8029DP supervisor identity or initial vectors");
    }
    let ram = loads.next().ok_or("missing supervisor SRAM segment")?;
    if loads.next().is_some()
        || ram.vaddr != SRAM_START
        || ram.check_ram(SRAM_START)? > BOOT_STACK_BOTTOM
        || ram.lma != origin + code.size
        || ram.size == 0
        || !ram.size.is_multiple_of(4)
        || ram.size > capacity - code.size
    {
        return Err("invalid supervisor SRAM initializer or physical Flash range");
    }
    let ram_bytes = ram.bytes(elf)?;
    let mut image = vec![u8::MAX; SUPERVISOR.start as usize];
    image[SECTOR_BYTES as usize..].fill(0);
    image.extend_from_slice(bytes);
    image.extend_from_slice(ram_bytes);
    // FR802x SDK v0.3.6 primary XIP header. OTA staging and copy flags start empty.
    let fields: [u32; 9] = [
        u32::MAX,
        0,
        code.size + ram.size,
        SUPERVISOR.start,
        0x4000,
        0x20,
        !crc_update(u32::MAX, &image[SUPERVISOR.start as usize..]),
        0x5152_5251,
        0x00d0_2e83,
    ];
    let (words, _) = image[..36].as_chunks_mut::<4>();
    for (field, out) in fields.into_iter().zip(words) {
        *out = field.to_le_bytes();
    }
    let header_crc = !crc_update(u32::MAX, &image[..36]);
    image[36..40].copy_from_slice(&header_crc.to_le_bytes());
    image[40..44].copy_from_slice(&0x5152_5251_u32.to_le_bytes());
    image[44..48].copy_from_slice(&0x8020_u32.to_le_bytes());
    Ok(image)
}

// The app is preloaded and read-only. The blank second journal sector is
// readable but only generation 1 in the first sector can be produced.
struct ProvisionImage<'a> {
    slot: Slot,
    payload: &'a [u8],
    journal: [u8; JOURNAL_BYTES],
}

impl<'a> ProvisionImage<'a> {
    fn new(slot: Slot, payload: &'a [u8]) -> Self {
        Self {
            slot,
            payload,
            journal: [u8::MAX; JOURNAL_BYTES],
        }
    }
}

fn relative_span(address: u32, len: usize, area: &Range<u32>) -> Option<Range<usize>> {
    let end = address.checked_add(u32::try_from(len).ok()?)?;
    (area.contains(&address) && end <= area.end && len != 0)
        .then(|| (address - area.start) as usize..(end - area.start) as usize)
}

impl Medium for ProvisionImage<'_> {
    fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Error> {
        if let Some(span) = relative_span(address, bytes.len(), &self.slot.range()) {
            bytes.fill(u8::MAX);
            if let Some(used) = self
                .payload
                .get(span.start..span.end.min(self.payload.len()))
            {
                bytes[..used.len()].copy_from_slice(used);
            }
        } else if let Some(span) = relative_span(address, bytes.len(), &JOURNAL[0]) {
            bytes.copy_from_slice(&self.journal[span]);
        } else if relative_span(address, bytes.len(), &JOURNAL[1]).is_some() {
            bytes.fill(u8::MAX);
        } else {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn erase(&mut self, _address: u32) -> Result<(), Error> {
        Err(Error::Invalid)
    }

    fn program(&mut self, address: u32, bytes: &[u8]) -> Result<(), Error> {
        let span = relative_span(address, bytes.len(), &JOURNAL[0]).ok_or(Error::Invalid)?;
        let page = PAGE_BYTES as usize;
        let old = &mut self.journal[span.clone()];
        if span.start / page != (span.end - 1) / page
            || old.iter().zip(bytes).any(|(&was, &new)| was & new != new)
        {
            return Err(Error::Invalid);
        }
        old.copy_from_slice(bytes);
        Ok(())
    }
}

fn initial_journal(
    elf: &[u8],
    slot: Slot,
    signed_proof: &[u8],
    release_key: &[u8],
) -> Result<[u8; JOURNAL_BYTES], PackError> {
    let (payload, body) = pack(elf, slot)?;
    let identity = read_identity(
        slot,
        &payload[IDENTITY_OFFSET..IDENTITY_OFFSET + IDENTITY_BYTES],
    )
    .ok_or("invalid linked FR8029DP identity")?;
    journal_for_payload(&payload, &body, slot, identity, signed_proof, release_key)
}

fn journal_for_payload(
    payload: &[u8],
    body: &[u8; MANIFEST_BYTES],
    slot: Slot,
    identity: LinkedIdentity,
    signed_proof: &[u8],
    release_key: &[u8],
) -> Result<[u8; JOURNAL_BYTES], PackError> {
    let proof: [u8; ENVELOPE_BYTES] = signed_proof
        .try_into()
        .map_err(|_| "expected a 136-byte signed release envelope")?;
    if !proof.starts_with(body) {
        return Err("the signed envelope does not match the linked application");
    }
    if release_key.len() != RELEASE_KEY_BYTES || release_key[0] != 4 {
        return Err("expected a 65-byte uncompressed SEC1 release public key");
    }
    let key =
        VerifyingKey::from_sec1_bytes(release_key).map_err(|_| "invalid release public key")?;
    let mut media = ProvisionImage::new(slot, payload);
    provision(
        &mut media,
        &key,
        slot,
        identity.runtime,
        &Envelope::from_bytes(proof),
    )
    .map_err(|_| "the initial image or signature could not be verified")?;
    if select_boot(&mut media, &key) != Ok(BootTarget::Confirmed(slot)) {
        return Err("the first journal record could not be selected at boot");
    }
    Ok(media.journal)
}

fn slot_argument(bank: &std::ffi::OsStr) -> Result<Slot, PackError> {
    match bank.to_str() {
        Some("A") => Ok(Slot::A),
        Some("B") => Ok(Slot::B),
        _ => Err("select FR8029DP slot A or B"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const USAGE: &str = "usage: fr8029dp-ab-pack payload|manifest A|B <ELF>\n       \
        fr8029dp-ab-pack ota-candidate A|B bare|freertos peripheral|dual <release> <ELF> <public-key.sec1> <new-directory>\n       \
        fr8029dp-ab-pack initial-journal A|B <ELF> <signed-envelope> <public-key.sec1>\n       \
        fr8029dp-ab-pack rom-image <supervisor-ELF>\n       \
        fr8029dp-ab-pack first-board A|B <supervisor-ELF> <app-ELF> <signed-envelope> <public-key.sec1> <new-directory>\n       \
        fr8029dp-ab-pack check-first-board A|B <supervisor-ELF> <app-ELF> <signed-envelope> <public-key.sec1> <directory> <backup> [--factory-trim <OTP-capture>] [staged|installed <backup-sha256> <readback>]\n       \
        fr8029dp-ab-pack check-ota-readback A|B <backup> <backup-sha256> <readback> [--confirmed <firmware.manifest> <public-key.sec1> | --rolled-back <trial-journal> <trial.manifest> <public-key.sec1>]";
    let arguments = env::args_os().skip(1).collect::<Vec<_>>();
    let mut stdout = io::stdout().lock();
    match arguments.as_slice() {
        [format, bank, path] if format == "payload" || format == "manifest" => {
            let slot = slot_argument(bank)?;
            let (payload, body) = pack(&fs::read(PathBuf::from(path))?, slot)?;
            stdout.write_all(if format == "payload" { &payload } else { &body })?;
        }
        [format, bank, runtime, role, sequence, elf, key, directory]
            if format == "ota-candidate" =>
        {
            let slot = slot_argument(bank)?;
            let runtime = match runtime.to_str() {
                Some("bare") => Runtime::BareMetal,
                Some("freertos") => Runtime::FreeRtos,
                _ => return Err("select FR8029DP runtime bare or freertos".into()),
            };
            let role = match role.to_str() {
                Some("peripheral") => Role::Peripheral,
                Some("dual") => Role::Dual,
                _ => return Err("select FR8029DP BLE role peripheral or dual".into()),
            };
            let release = sequence
                .to_str()
                .and_then(|value| value.parse::<std::num::NonZeroU32>().ok())
                .ok_or("expected a positive u32 release sequence")?
                .get();
            let expected = LinkedIdentity {
                runtime,
                role,
                release,
            };
            let (payload, body) = ota_candidate(
                &fs::read(PathBuf::from(elf))?,
                slot,
                expected,
                &fs::read(PathBuf::from(key))?,
            )?;
            let directory = PathBuf::from(directory);
            // Create a fresh set and publish the body only after both writes succeed.
            fs::create_dir(&directory)?;
            fs::File::create_new(directory.join("firmware.bin"))?.write_all(&payload)?;
            let pending = directory.join("firmware.manifest.part");
            fs::File::create_new(&pending)?.write_all(&body)?;
            fs::rename(pending, directory.join("firmware.manifest"))?;
        }
        [format, bank, path, proof, key] if format == "initial-journal" => {
            let slot = slot_argument(bank)?;
            let journal = initial_journal(
                &fs::read(PathBuf::from(path))?,
                slot,
                &fs::read(PathBuf::from(proof))?,
                &fs::read(PathBuf::from(key))?,
            )?;
            stdout.write_all(&journal)?;
        }
        [format, path] if format == "rom-image" => {
            stdout.write_all(&rom_image(&fs::read(PathBuf::from(path))?)?)?;
        }
        [format, bank, backup, pin, after, args @ ..] if format == "check-ota-readback" => {
            let report = readback::check_ota_readback(
                slot_argument(bank)?,
                Path::new(backup),
                pin,
                Path::new(after),
                args,
            )?;
            stdout.write_all(report.as_bytes())?;
        }
        [format, bank, boot, app, proof, key, directory, args @ ..]
            if (format == "first-board" && args.is_empty()) || format == "check-first-board" =>
        {
            let bundle = first_board(
                &fs::read(PathBuf::from(boot))?,
                &fs::read(PathBuf::from(app))?,
                slot_argument(bank)?,
                &fs::read(PathBuf::from(proof))?,
                &fs::read(PathBuf::from(key))?,
            )?;
            let directory = PathBuf::from(directory);
            if format == "first-board" {
                bundle.write(&directory)?;
            } else {
                stdout.write_all(
                    readback::check_first_board(&bundle, &directory, args)?.as_bytes(),
                )?;
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use readback::{Phase, verify_baseline, verify_readback};

    const CODE: usize = 512;
    const SEGMENT_BYTES: u32 = 516;

    fn half(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn word(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn record(bytes: &mut [u8], id: usize, fields: [u32; 8]) {
        for (index, field) in fields.into_iter().enumerate() {
            word(bytes, HEADER + id * PROGRAM + index * 4, field);
        }
    }

    fn image(slot: Slot) -> Vec<u8> {
        let entry = slot.xip_start() + 513;
        let mut bytes = vec![0; CODE + SEGMENT_BYTES as usize + 4];
        bytes[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        half(&mut bytes, 16, 2);
        half(&mut bytes, 18, 40);
        word(&mut bytes, 20, 1);
        word(&mut bytes, 24, entry);
        word(&mut bytes, 28, HEADER as u32);
        half(&mut bytes, 40, HEADER as u16);
        half(&mut bytes, 42, PROGRAM as u16);
        half(&mut bytes, 44, 3);
        let xip = slot.xip_start();
        record(
            &mut bytes,
            0,
            [1, CODE as u32, xip, xip, SEGMENT_BYTES, SEGMENT_BYTES, 5, 4],
        );
        record(
            &mut bytes,
            1,
            [
                1,
                CODE as u32 + SEGMENT_BYTES,
                SRAM_START,
                xip + SEGMENT_BYTES,
                4,
                4,
                6,
                4,
            ],
        );
        record(
            &mut bytes,
            2,
            [1, 0, SRAM_START + 8, SRAM_START + 8, 0, 16, 6, 8],
        );
        word(&mut bytes, CODE, SRAM_START + 4096);
        word(&mut bytes, CODE + 4, entry);
        let fields = &mut bytes[CODE + IDENTITY_OFFSET..][..IDENTITY_BYTES];
        fields[..4].copy_from_slice(b"DPAB");
        half(fields, 4, LAYOUT_VERSION);
        fields[6..9].copy_from_slice(&[2, 2, slot as u8]);
        word(fields, 12, 9);
        fields[16..].copy_from_slice(&CLASS);
        bytes
    }

    #[test]
    fn canonical_body_covers_the_slot_identity_and_initialized_data() {
        let elf = image(Slot::B);
        let (payload, body) = pack(&elf, Slot::B).expect("valid slot B executable");
        assert_eq!(payload, elf[CODE..]);
        assert_eq!(&body[..4], b"MFU1");
        assert_eq!(&body[4..20], &CLASS);
        assert_eq!(&body[22..25], &[2, 2, 2]);
        assert_eq!(u32_at(&body, 28), 9);
        assert_eq!(&body[32..], &manifest(&payload).expect("image digest"));
        assert!(pack(&elf, Slot::A).is_err());
    }

    #[test]
    fn rejects_corrupted_targets_and_loads_before_returning_any_bytes() {
        let slot = Slot::A;
        let elf = image(slot);
        let mut corrupted = elf.clone();
        corrupted[CODE + IDENTITY_OFFSET + 16] ^= 1;
        assert!(pack(&corrupted, slot).is_err());
        assert!(pack(&elf[..CODE + SEGMENT_BYTES as usize + 2], slot).is_err());
        for (offset, value) in [
            (24, Slot::B.xip_start() + 513),
            (28, u32::MAX),
            (HEADER + PROGRAM + 12, slot.xip_start() + SEGMENT_BYTES + 1),
            (HEADER + 2 * PROGRAM + 8, SRAM_START),
        ] {
            let mut corrupted = elf.clone();
            word(&mut corrupted, offset, value);
            assert!(pack(&corrupted, slot).is_err(), "offset {offset}");
        }
    }

    #[test]
    fn emits_a_stable_generation_for_each_slot() {
        use fr8029dp_bringup::ab_ota::{BootTarget, select_boot};
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};

        let signer = SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key();
        for slot in [Slot::A, Slot::B] {
            let elf = image(slot);
            let (payload, body) = pack(&elf, slot).expect("candidate");
            let signature: Signature = signer.sign(&body);
            let proof = Envelope::new(body, signature.to_bytes().into()).encode();
            let journal = initial_journal(&elf, slot, &proof, key.to_sec1_point(false).as_bytes())
                .expect("matching provisioning inputs");
            assert_eq!(&journal[..12], b"\x01\0\0\0DPBJ\x01\0\0\0");
            assert_eq!(&journal[260..264], b"MFJC");
            assert!(journal[264..].iter().all(|&byte| byte == 0xff));
            let mut media = ProvisionImage::new(slot, &payload);
            media.journal = journal;
            assert_eq!(
                select_boot(&mut media, key),
                Ok(BootTarget::Confirmed(slot))
            );
            assert_eq!(media.journal, journal);
        }
    }

    #[test]
    fn rejects_wrong_key_signature_image_and_slot_before_producing_a_record() {
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};

        let signer = SigningKey::from_slice(&[12; 32]).expect("test signer");
        let other = SigningKey::from_slice(&[13; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        let wrong_key = other.verifying_key().to_sec1_point(false);
        let elf = image(Slot::B);
        let (_, body) = pack(&elf, Slot::B).expect("candidate");
        let signature: Signature = signer.sign(&body);
        let proof = Envelope::new(body, signature.to_bytes().into()).encode();
        assert!(initial_journal(&elf, Slot::B, &proof, wrong_key.as_bytes()).is_err());
        assert!(initial_journal(&elf, Slot::B, &proof[..proof.len() - 1], key.as_bytes()).is_err());
        assert!(initial_journal(&elf, Slot::A, &proof, key.as_bytes()).is_err());
        assert!(initial_journal(&image(Slot::A), Slot::A, &proof, key.as_bytes()).is_err());
        let mut corrupted = proof;
        corrupted[MANIFEST_BYTES] ^= 1;
        assert!(initial_journal(&elf, Slot::B, &corrupted, key.as_bytes()).is_err());
        let mut changed = elf;
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(initial_journal(&changed, Slot::B, &proof, key.as_bytes()).is_err());
    }

    fn supervisor() -> Vec<u8> {
        let mut elf = image(Slot::A);
        let origin = 0x1000_2000;
        let entry = origin + 513;
        half(&mut elf, 44, 2);
        word(&mut elf, 24, entry);
        record(
            &mut elf,
            0,
            [
                1,
                CODE as u32,
                origin,
                origin,
                SEGMENT_BYTES,
                SEGMENT_BYTES,
                5,
                4,
            ],
        );
        record(
            &mut elf,
            1,
            [
                1,
                CODE as u32 + SEGMENT_BYTES,
                SRAM_START,
                origin + SEGMENT_BYTES,
                4,
                16,
                6,
                4,
            ],
        );
        word(&mut elf, CODE, 0x2000_8000);
        word(&mut elf, CODE + 4, entry);
        elf[CODE + IDENTITY_OFFSET..][..24].copy_from_slice(b"DPBS\x02\0\0\0MoteFR8029DP-EV1");
        elf
    }

    #[test]
    fn packages_the_supervisor_as_the_sdk_primary_image() {
        let elf = supervisor();
        let image = rom_image(&elf).expect("valid supervisor");
        let boot = &image[..0x2000];
        assert_eq!(image[0x2000..], elf[CODE..]);
        let fields = [
            u32::MAX,
            0,
            SEGMENT_BYTES + 4,
            0x2000,
            0x4000,
            0x20,
            !moteframe_ota::crc_update(u32::MAX, &elf[CODE..]),
            0x5152_5251,
            0x00d0_2e83,
            !moteframe_ota::crc_update(u32::MAX, &boot[..36]),
            0x5152_5251,
            0x8020,
        ];
        for (index, value) in fields.into_iter().enumerate() {
            assert_eq!(u32_at(boot, index * 4), value);
        }
        assert!(boot[48..0x1000].iter().all(|&byte| byte == u8::MAX));
        assert!(boot[0x1000..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn refuses_wrong_boot_identity_out_of_range_loads_and_invalid_vectors() {
        let elf = supervisor();
        assert!(rom_image(&image(Slot::A)).is_err());
        assert!(rom_image(&elf[..elf.len() - 1]).is_err());
        for (offset, value) in [
            (CODE + IDENTITY_OFFSET, u32::from_le_bytes(*b"DPAB")),
            (CODE + IDENTITY_OFFSET + 4, 1),
            (CODE, 0x2001_8000),
            (CODE + 4, 0x1000_e001),
            (CODE + 4, 0x1000_2200),
            (HEADER + 12, 0x1008_0000),
            (HEADER + 16, 0xc004),
            (HEADER + PROGRAM + 12, 0x1000_e000),
            (HEADER + PROGRAM + 20, 0x2004),
        ] {
            let mut broken = elf.clone();
            word(&mut broken, offset, value);
            assert!(rom_image(&broken).is_err(), "offset {offset}");
        }
    }

    fn signed_input(
        slot: Slot,
        embedded_key: &[u8],
        signer: &p256::ecdsa::SigningKey,
    ) -> (Vec<u8>, [u8; ENVELOPE_BYTES]) {
        use p256::ecdsa::{Signature, signature::Signer};

        let mut app = image(slot);
        app[CODE + IDENTITY_OFFSET + IDENTITY_BYTES..][..65].copy_from_slice(embedded_key);
        let (_, body) = pack(&app, slot).expect("valid linked slot");
        let signature: Signature = signer.sign(&body);
        (
            app,
            Envelope::new(body, signature.to_bytes().into()).encode(),
        )
    }

    #[test]
    fn ota_candidate_preserves_the_canonical_payload_and_manifest_for_each_profile() {
        let signer = p256::ecdsa::SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        for slot in [Slot::A, Slot::B] {
            for runtime in [Runtime::BareMetal, Runtime::FreeRtos] {
                for role in [Role::Peripheral, Role::Dual] {
                    let (mut elf, _) = signed_input(slot, key.as_bytes(), &signer);
                    elf[CODE + IDENTITY_OFFSET + 6] = runtime as u8;
                    elf[CODE + IDENTITY_OFFSET + 7] = role as u8;
                    let expected = LinkedIdentity {
                        runtime,
                        role,
                        release: 9,
                    };
                    assert_eq!(
                        ota_candidate(&elf, slot, expected, key.as_bytes()),
                        pack(&elf, slot)
                    );
                }
            }
        }
    }

    #[test]
    fn ota_candidate_rejects_a_demo_or_an_elf_for_a_different_release() {
        let signer = p256::ecdsa::SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        let other = p256::ecdsa::SigningKey::from_slice(&[13; 32]).expect("test signer");
        let other_key = other.verifying_key().to_sec1_point(false);
        let slot = Slot::B;
        let expected = LinkedIdentity {
            runtime: Runtime::FreeRtos,
            role: Role::Dual,
            release: 9,
        };
        let demo = image(slot);
        assert!(pack(&demo, slot).is_ok());
        assert!(ota_candidate(&demo, slot, expected, key.as_bytes()).is_err());

        let (elf, _) = signed_input(slot, key.as_bytes(), &signer);
        assert!(ota_candidate(&elf, slot.other(), expected, key.as_bytes()).is_err());
        assert!(ota_candidate(&elf, slot, expected, other_key.as_bytes()).is_err());
        for mismatch in [
            LinkedIdentity {
                runtime: Runtime::BareMetal,
                ..expected
            },
            LinkedIdentity {
                role: Role::Peripheral,
                ..expected
            },
            LinkedIdentity {
                release: 10,
                ..expected
            },
        ] {
            assert!(ota_candidate(&elf, slot, mismatch, key.as_bytes()).is_err());
        }

        let invalid_point = [4_u8; RELEASE_KEY_BYTES];
        let (invalid, _) = signed_input(slot, &invalid_point, &signer);
        assert!(ota_candidate(&invalid, slot, expected, &invalid_point).is_err());
    }

    #[test]
    fn first_board_binds_both_linked_keys_and_keeps_the_record_inside_layout() {
        use p256::ecdsa::SigningKey;

        let signer = SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        let alternate = SigningKey::from_slice(&[13; 32]).expect("test signer");
        let other_key = alternate.verifying_key().to_sec1_point(false);
        let mut boot = supervisor();
        let boot_key_offset = CODE + IDENTITY_OFFSET + 24;
        boot[boot_key_offset..][..65].copy_from_slice(key.as_bytes());
        for slot in [Slot::A, Slot::B] {
            let (app, proof) = signed_input(slot, key.as_bytes(), &signer);
            let bundle = first_board(&boot, &app, slot, &proof, key.as_bytes())
                .expect("all release material matches");
            let files = bundle.files();
            assert_eq!(
                files.map(|file| file.offset),
                [0, slot.range().start, JOURNAL[0].start]
            );
            assert!(
                files
                    .iter()
                    .all(|file| file.bytes.len().is_multiple_of(4096))
            );
            assert_eq!(&files[1].bytes[..SEGMENT_BYTES as usize + 4], &app[CODE..]);
            assert_eq!(&files[2].bytes[260..264], b"MFJC");
            assert!(first_board(&boot, &app, slot.other(), &proof, key.as_bytes()).is_err());
            assert!(first_board(&boot, &app, slot, &proof, other_key.as_bytes()).is_err());

            // Even a valid release signature cannot authorize a mixed-key package.
            let (wrong_app, signed_wrong_app) = signed_input(slot, other_key.as_bytes(), &signer);
            assert!(initial_journal(&wrong_app, slot, &signed_wrong_app, key.as_bytes()).is_ok());
            assert!(
                first_board(&boot, &wrong_app, slot, &signed_wrong_app, key.as_bytes()).is_err()
            );
            let mut wrong_boot = boot.clone();
            wrong_boot[boot_key_offset..][..65].copy_from_slice(other_key.as_bytes());
            assert!(rom_image(&wrong_boot).is_ok());
            assert!(first_board(&wrong_boot, &app, slot, &proof, key.as_bytes()).is_err());
        }
    }

    #[test]
    fn unit_first_board_requires_the_signed_firmware_calibration_and_a_valid_capture() {
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};

        let signer = SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        let mut boot = supervisor();
        boot[CODE + IDENTITY_OFFSET + 24..][..65].copy_from_slice(key.as_bytes());
        let (mut app, legacy_proof) = signed_input(Slot::A, key.as_bytes(), &signer);
        let legacy = first_board(&boot, &app, Slot::A, &legacy_proof, key.as_bytes()).unwrap();
        assert_eq!(legacy.verify_factory_trim(None).unwrap(), None);

        let mut valid = [0_u8; 160];
        valid[0] = 7;
        valid[0x86] = 2;
        valid[0x5d] = 4;
        valid[0x6c] = 1;
        let seal = |capture: &mut [u8; 160]| {
            let crc = !crc_update(u32::MAX, &capture[..156]);
            capture[156..].copy_from_slice(&crc.to_le_bytes());
        };
        seal(&mut valid);
        assert!(legacy.verify_factory_trim(Some(&valid)).is_err());
        let mut other = valid;
        other[0x9b] ^= 1;
        seal(&mut other);

        let mut invalid = valid;
        invalid[0x86] = 3;
        seal(&mut invalid);
        let prepare = |input: &mut [u8], trim: &[u8]| {
            let start = CODE + IDENTITY_OFFSET + IDENTITY_BYTES + RELEASE_KEY_BYTES;
            input[start..][..14]
                .copy_from_slice(b"DPF\x01\x67\x45\x23\x01\xe5\xd4\xc3\xb2\xa1\xd5");
            input[start + 14..][..32].copy_from_slice(&manifest(trim).unwrap()[8..]);
            let (_, body) = pack(input, Slot::A).unwrap();
            let signature: Signature = signer.sign(&body);
            Envelope::new(body, signature.to_bytes().into()).encode()
        };
        let proof = prepare(&mut app, &valid);
        let bundle = first_board(&boot, &app, Slot::A, &proof, key.as_bytes()).unwrap();
        let digest = provision_files::sha256_hex(&valid).unwrap();
        assert_eq!(
            bundle.verify_factory_trim(Some(&valid)).unwrap(),
            Some(digest.clone())
        );
        assert!(
            bundle
                .receipt()
                .unwrap()
                .contains(&format!("factory_trim_sha256\t{digest}"))
        );
        assert!(bundle.verify_factory_trim(None).is_err());
        assert!(bundle.verify_factory_trim(Some(&valid[..159])).is_err());
        assert!(
            bundle
                .verify_factory_trim(Some(&other))
                .unwrap_err()
                .contains("SHA-256")
        );

        let signed_invalid = prepare(&mut app, &invalid);
        let bundle = first_board(&boot, &app, Slot::A, &signed_invalid, key.as_bytes()).unwrap();
        assert!(
            bundle
                .verify_factory_trim(Some(&invalid))
                .unwrap_err()
                .contains("calibration")
        );
    }

    #[test]
    fn first_board_readback_pins_the_backup_and_compares_every_flash_byte() {
        use fr8029dp_bringup::ab_layout::{CONFIG, FLASH_BYTES, FLASH_ENV};
        use p256::ecdsa::SigningKey;

        let signer = SigningKey::from_slice(&[12; 32]).expect("test signer");
        let key = signer.verifying_key().to_sec1_point(false);
        let mut boot = supervisor();
        boot[CODE + IDENTITY_OFFSET + 24..][..65].copy_from_slice(key.as_bytes());
        let mut before = vec![0xa5; FLASH_BYTES as usize];
        before[JOURNAL[0].start as usize..JOURNAL[1].end as usize].fill(u8::MAX);
        let digest = verify_baseline(&before).expect("complete capture with both journals erased");
        let mut wrong_before = before.clone();
        wrong_before[JOURNAL[1].end as usize - 1] = 0xfe;
        assert!(verify_baseline(&wrong_before).is_err());
        assert!(verify_baseline(&before[..before.len() - 1]).is_err());

        for slot in [Slot::A, Slot::B] {
            let (app, proof) = signed_input(slot, key.as_bytes(), &signer);
            let bundle =
                first_board(&boot, &app, slot, &proof, key.as_bytes()).expect("test package");
            let [primary, application, journal] = bundle.files();
            let overlay = |flash: &mut [u8], offset: u32, bytes: &[u8]| {
                flash[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
            };
            let mut after = before.clone();
            overlay(&mut after, application.offset, application.bytes);
            overlay(&mut after, journal.offset, journal.bytes);
            assert!(verify_readback(&bundle, &before, &digest, &after, Phase::Staged).is_ok());
            assert!(verify_readback(&bundle, &before, &digest, &after, Phase::Installed).is_err());
            assert!(
                verify_readback(&bundle, &before, &"0".repeat(64), &after, Phase::Staged).is_err()
            );
            overlay(&mut after, primary.offset, primary.bytes);
            assert!(verify_readback(&bundle, &before, &digest, &after, Phase::Installed).is_ok());
            assert!(verify_readback(&bundle, &before, &digest, &after, Phase::Staged).is_err());
            assert!(
                verify_readback(&bundle, &before, &digest, &after[1..], Phase::Installed).is_err()
            );

            for offset in [
                0,
                application.offset,
                journal.offset + 256,
                application.offset + application.bytes.len() as u32 - 1,
                FLASH_ENV.start,
                CONFIG[0].start,
                CONFIG[1].start,
                JOURNAL[1].start,
                slot.other().range().start,
                FLASH_BYTES - 1,
            ] {
                after[offset as usize] ^= 1;
                let error = verify_readback(&bundle, &before, &digest, &after, Phase::Installed)
                    .expect_err("one altered byte must fail");
                assert!(error.contains(&format!("{offset:#07x}")), "{error}");
                after[offset as usize] ^= 1;
            }
        }
    }
}
