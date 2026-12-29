//! Build off-device provisioning bytes from two final, slot-linked applications.
#[path = "pack_manifests/verify_boot.rs"]
mod verify_boot;

use fr8026d_bringup::product::{
    Approvals, JOURNAL_RANGES, MANIFEST_AREA, boot_map, sectors, slots,
};
use fr8026d_chip::qspi::ota::{Error as Fault, JournalStore, Medium, manifest};
use std::{env, fs, io::Write, path::PathBuf};

struct FactoryPages([[u8; 4096]; 2]);
impl FactoryPages {
    fn locate(offset: u32, n: usize) -> Result<(usize, usize), Fault> {
        JOURNAL_RANGES
            .iter()
            .enumerate()
            .find_map(|(i, r)| {
                let start = offset.checked_sub(r.start)? as usize;
                if start < 4096 && n <= 4096 - start {
                    Some((i, start))
                } else {
                    None
                }
            })
            .ok_or(Fault::Invalid)
    }
}
impl Medium for &mut FactoryPages {
    fn read(&mut self, off: u32, out: &mut [u8]) -> Result<(), Fault> {
        let (i, s) = FactoryPages::locate(off, out.len())?;
        out.copy_from_slice(&self.0[i][s..s + out.len()]);
        Ok(())
    }
    fn erase(&mut self, off: u32) -> Result<(), Fault> {
        let (i, _) = FactoryPages::locate(off, 4096)?;
        self.0[i].fill(0xff);
        Ok(())
    }
    fn program(&mut self, off: u32, bytes: &[u8]) -> Result<(), Fault> {
        let (i, s) = FactoryPages::locate(off, bytes.len())?;
        if bytes.is_empty() || bytes.len() > 256 - (s % 256) {
            return Err(Fault::Invalid);
        }
        for (dest, src) in self.0[i][s..].iter_mut().zip(bytes) {
            *dest &= src;
        }
        Ok(())
    }
}
fn invalid(e: Fault) -> String {
    format!("invalid product provisioning: {e:?}")
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "verify-boot") {
        if args.len() != 3 {
            return Err(
                "usage: fr8026d-pack-manifests verify-boot PRIVATE_NOR_READBACK VTOR_READBACK"
                    .into(),
            );
        }
        return verify_boot::report(&args[1], &args[2]);
    }
    if args.len() != 4 {
        return Err(
            "usage: fr8026d-pack-manifests SLOT_A.raw SLOT_B.raw a|b NEW_OUTPUT_DIRECTORY".into(),
        );
    }
    let confirmed = match args[2].to_str() {
        Some("a") => 0,
        Some("b") => 1,
        _ => return Err("initial slot must be a or b".into()),
    };
    let a = fs::read(&args[0])?;
    let b = fs::read(&args[1])?;
    let record = Approvals::encode([
        manifest(&a).ok_or("oversized slot A image")?,
        manifest(&b).ok_or("oversized slot B image")?,
    ]);
    let approvals = Approvals::decode(&record).map_err(invalid)?;
    let map = boot_map().map_err(invalid)?;
    for (image, raw) in approvals.0.into_iter().zip([a, b]) {
        map.verify(image, &raw).map_err(invalid)?;
    }
    let mut pages = FactoryPages([[0xff; 4096]; 2]);
    JournalStore::new(
        &mut pages,
        slots().map_err(invalid)?,
        sectors().map_err(invalid)?,
    )
    .map_err(invalid)?
    .provision(approvals.0[confirmed])
    .map_err(invalid)?;
    let dir = PathBuf::from(&args[3]);
    fs::create_dir(&dir)?;
    for (name, bytes, offset) in [
        ("manifests.bin", &record[..], MANIFEST_AREA.start),
        ("journal-a.bin", &pages.0[0][..], JOURNAL_RANGES[0].start),
        ("journal-b.bin", &pages.0[1][..], JOURNAL_RANGES[1].start),
    ] {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(name))?;
        f.write_all(bytes)?;
        println!("{name} NOR offset {offset:#010x}, {} bytes", bytes.len());
    }
    Ok(())
}
