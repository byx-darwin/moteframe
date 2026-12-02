//! Host-side evidence for an interrupted Mac acceptance run. Read both files
//! from one halted target. Return only public identity fields and the digest.
use super::FactoryPages;
use fr8026d_bringup::{
    credentials,
    product::{self, Approvals, JOURNAL_RANGES, MANIFEST_AREA, RESERVED, boot_map, sectors, slots},
};
use fr8026d_chip::qspi::{
    CAPACITY,
    ota::{BootState, BootStore, Error, JournalStore},
};
use std::{ffi::OsStr, fs, io::Write};

fn evidence(nor: &[u8], vtor: u32, credential: u32) -> Result<[u8; 134], Error> {
    if nor.len() != CAPACITY as usize {
        return Err(Error::Invalid);
    }
    let end = credential
        .checked_add(credentials::RECORD_BYTES as u32)
        .ok_or(Error::Invalid)?;
    if !RESERVED
        .iter()
        .any(|r| r.start <= credential && end <= r.end)
    {
        return Err(Error::Invalid);
    }
    let record = nor
        .get(credential as usize..end as usize)
        .and_then(|r| r.try_into().ok())
        .ok_or(Error::Invalid)?;
    if !credentials::is_committed(record) {
        return Err(Error::Invalid);
    }
    let start = MANIFEST_AREA.start as usize;
    let approvals = Approvals::decode(
        nor[start..start + product::RECORD_BYTES]
            .try_into()
            .map_err(|_| Error::Invalid)?,
    )?;
    let mut pages = FactoryPages([[0xff; 4096]; 2]);
    for (page, range) in pages.0.iter_mut().zip(&JOURNAL_RANGES) {
        page.copy_from_slice(&nor[range.start as usize..range.end as usize]);
    }
    let state = JournalStore::new(&mut pages, slots()?, sectors()?)?.load()?;
    let BootState::Stable(active) = state else {
        return Err(Error::Pending);
    };
    if !approvals.0.contains(&active) {
        return Err(Error::Invalid);
    }
    let offset = active.area.range().start as usize;
    let length = u32::from_le_bytes(
        active.manifest[..4]
            .try_into()
            .map_err(|_| Error::Invalid)?,
    ) as usize;
    let vectors = boot_map()?.verify(active, &nor[offset..offset + length])?;
    if vectors.table != vtor {
        return Err(Error::Invalid);
    }
    let mut proof = [0; 134];
    proof[..6].copy_from_slice(&record[4..10]);
    proof[6..102].copy_from_slice(&record[26..122]);
    proof[102..].copy_from_slice(&active.manifest[8..]);
    Ok(proof)
}

pub(super) fn report(nor: &OsStr, vtor: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let offset = option_env!("FR26_MAINTENANCE_CREDENTIAL_OFFSET")
        .ok_or("rebuild this tool with the target's FR26_MAINTENANCE_CREDENTIAL_OFFSET")?;
    let offset = u32::from_str_radix(offset.trim_start_matches("0x"), 16)?;
    let meta = fs::symlink_metadata(nor)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(
                "NOR readback contains private credentials; set permissions to 0600".into(),
            );
        }
    }
    if !meta.is_file() || meta.len() != u64::from(CAPACITY) || fs::metadata(vtor)?.len() != 4 {
        return Err("expected a complete NOR image and a four-byte VTOR readback".into());
    }
    let vtor = u32::from_le_bytes(
        fs::read(vtor)?
            .try_into()
            .map_err(|_| "invalid VTOR length")?,
    );
    let proof = evidence(&fs::read(nor)?, vtor, offset)
        .map_err(|e| format!("no confirmed running application in this capture: {e:?}"))?;
    std::io::stdout().lock().write_all(&proof)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr8026d_chip::qspi::ota::manifest;
    use moteframe_ota::crc_update;

    #[test]
    fn only_the_approved_running_and_confirmed_application_yields_evidence() {
        let mut nor = vec![0xff; CAPACITY as usize];
        let areas = slots().unwrap();
        let manifests = areas.map(|area| {
            let offset = area.range().start as usize;
            let image = &mut nor[offset..offset + 512];
            image[..4].copy_from_slice(&product::APP_STACK.end.to_le_bytes());
            image[4..8].copy_from_slice(&(0x1000_0111 + offset as u32).to_le_bytes());
            manifest(image).unwrap()
        });
        let pinned = Approvals::encode(manifests);
        let start = MANIFEST_AREA.start as usize;
        nor[start..start + pinned.len()].copy_from_slice(&pinned);
        let credential = RESERVED
            .iter()
            .find(|r| r.end - r.start >= 132)
            .unwrap()
            .start;
        let record = &mut nor[credential as usize..credential as usize + 132];
        record[..4].copy_from_slice(b"M26A");
        record[4..122].fill(0x25);
        record[10..26].fill(0x88);
        record[122..124].copy_from_slice(&[1, 0]);
        let crc = !crc_update(u32::MAX, &record[..124]);
        record[124..128].copy_from_slice(&crc.to_le_bytes());
        record[128..].copy_from_slice(b"DONE");
        let [a, b] = Approvals::decode(&pinned).unwrap().0;
        let [va, vb] = areas.map(|a| 0x1000_0000 + a.range().start);
        let mut pages = FactoryPages([[0xff; 4096]; 2]);
        let mut previous = None;
        for state in [
            BootState::Stable(a),
            BootState::Pending {
                confirmed: a,
                trial: b,
            },
            BootState::Attempted {
                confirmed: a,
                trial: b,
            },
            BootState::Stable(b),
        ] {
            let mut journal = JournalStore::new(&mut pages, areas, sectors().unwrap()).unwrap();
            match previous {
                None => journal.provision(a).unwrap(),
                Some(old) => journal.replace(old, state).unwrap(),
            }
            previous = Some(state);
            for (p, r) in pages.0.iter().zip(&JOURNAL_RANGES) {
                nor[r.start as usize..r.end as usize].copy_from_slice(p);
            }
            let result = evidence(&nor, vb, credential);
            if state == BootState::Stable(b) {
                let proof = result.unwrap();
                assert_eq!(&proof[..102], &[0x25; 102]);
                assert_eq!(&proof[102..], &b.manifest[8..]);
                assert!(evidence(&nor, va, credential).is_err());
            } else {
                assert!(result.is_err());
                if state == BootState::Stable(a) {
                    assert_eq!(
                        &evidence(&nor, va, credential).unwrap()[102..],
                        &a.manifest[8..]
                    );
                }
            }
        }
        // Corrupt the running payload, factory credential and approval record in turn.
        for offset in [
            b.area.range().start as usize + 511,
            credential as usize + 130,
            start + 91,
        ] {
            nor[offset] ^= 1;
            assert!(evidence(&nor, vb, credential).is_err());
            nor[offset] ^= 1;
        }
        assert!(evidence(&nor[..nor.len() - 1], vb, credential).is_err());
        assert!(evidence(&nor, vb, u32::MAX).is_err());
    }
}
