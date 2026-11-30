//! Host NOR and reference copy loop. No target or ROM instructions are executed.
#![cfg(feature = "ota-v1")]
#![allow(
    clippy::unwrap_used,
    reason = "invalid fixture values must fail the test"
)]
use fr8029d_bringup::{
    flash_layout::{APP, COPY_UNIT, STAGING, UpgradePlan},
    ota::{Error, INFO, MAGIC, MARKER, Receiver},
};
use sha2::{Digest, Sha256};

#[path = "common/ota_medium.rs"]
mod ota_medium;
use ota_medium::{Nor, begin, crc32, image};

fn data_frame(offset: usize, data: &[u8]) -> Vec<u8> {
    [
        &[2][..],
        &u32::try_from(offset).unwrap().to_le_bytes(),
        data,
    ]
    .concat()
}

fn resume_frame(data: &[u8], offset: u32) -> Vec<u8> {
    let mut frame = begin(u32::try_from(data.len()).unwrap(), crc32(data));
    frame[0] = 4;
    frame.extend(offset.to_le_bytes());
    frame
}

#[test]
fn reconnect_can_replay_only_the_unconfirmed_sector() {
    let mut nor = Nor::new();
    let data = image(4403);
    let trusted = fr8029d_bringup::ota::manifest(&data).unwrap();
    {
        let mut rx = Receiver::new(&mut nor, trusted);
        rx.receive(&begin(4403, crc32(&data))).unwrap();
        rx.receive(&data_frame(0, &data[..4370])).unwrap();
        rx.suspend();
        assert_eq!(
            rx.receive(&data_frame(4370, &data[4370..])),
            Err(Error::Invalid)
        );
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
        assert_eq!(rx.receive(&resume_frame(&data, 4097)), Err(Error::Invalid));
        assert_eq!(rx.receive(&resume_frame(&data, 8192)), Err(Error::Invalid));
        let mut wrong_manifest = resume_frame(&data, 4096);
        wrong_manifest[5] ^= 1;
        assert_eq!(rx.receive(&wrong_manifest), Err(Error::Invalid));
        rx.receive(&resume_frame(&data, 4096)).unwrap();
        for (index, bytes) in data[4096..].chunks(15).enumerate() {
            rx.receive(&data_frame(4096 + index * 15, bytes)).unwrap();
        }
        rx.receive(&[3]).unwrap();
    }
    assert_eq!(nor.word(MARKER), MAGIC);
    assert_eq!(
        nor.erased.iter().filter(|&&a| a == STAGING.start).count(),
        1
    );
    assert_eq!(
        nor.erased
            .iter()
            .filter(|&&a| a == STAGING.start + 4096)
            .count(),
        2
    );
    let start = STAGING.start as usize;
    assert_eq!(nor.bytes[start..start + data.len()], data);
    nor.check_neighbors();
}

#[test]
fn old_begin_restarts_and_a_reboot_has_no_resume_checkpoint() {
    let mut nor = Nor::new();
    let data = image(257);
    let trusted = fr8029d_bringup::ota::manifest(&data).unwrap();
    let start = begin(257, crc32(&data));
    {
        let mut rx = Receiver::new(&mut nor, trusted);
        rx.receive(&start).unwrap();
        rx.receive(&data_frame(0, &data[..256])).unwrap();
        rx.suspend();
        rx.receive(&start).unwrap();
        rx.receive(&data_frame(0, &data[..256])).unwrap();
    }
    let mutations = nor.mutations;
    let mut rx = Receiver::new(&mut nor, trusted);
    assert_eq!(rx.receive(&resume_frame(&data, 0)), Err(Error::Invalid));
    assert_eq!(nor.mutations, mutations);
    assert_ne!(nor.word(MARKER), MAGIC);
}

fn download(nor: &mut Nor, payload: &[u8], digest: [u8; 32]) -> Result<(), Error> {
    let mut trusted = fr8029d_bringup::ota::manifest(payload).unwrap();
    trusted[8..].copy_from_slice(&digest);
    let mut rx = Receiver::new(nor, trusted);
    rx.receive(&begin(
        u32::try_from(payload.len()).unwrap(),
        crc32(payload),
    ))?;
    for (i, chunk) in payload.chunks(15).enumerate() {
        rx.receive(
            &[
                &[2][..],
                &u32::try_from(i * 15).unwrap().to_le_bytes(),
                chunk,
            ]
            .concat(),
        )?;
    }
    rx.receive(&[3])
}

#[test]
fn rejects_before_first_mutation_and_never_publishes_bad_readback() {
    let mut nor = Nor::new();
    {
        let oversized = image(0x3a001);
        let mut rx = Receiver::new(
            &mut nor,
            fr8029d_bringup::ota::manifest(&oversized).unwrap(),
        );
        assert_eq!(
            rx.receive(&begin(0x3a001, crc32(&oversized))),
            Err(Error::Invalid)
        );
        assert_eq!(rx.receive(&[2, 0, 0, 0, 0, 5]), Err(Error::Invalid));
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
    }
    assert_eq!(nor.mutations, 0);
    let data = image(257);
    let digest = Sha256::digest(&data).into();
    // Drop the receiver after the first page reached NOR, keep only the medium.
    {
        let mut rx = Receiver::new(&mut nor, fr8029d_bringup::ota::manifest(&data).unwrap());
        rx.receive(&begin(257, crc32(&data))).unwrap();
        rx.receive(&[&[2, 0, 0, 0, 0][..], &data[..256]].concat())
            .unwrap();
    }
    assert_ne!(nor.word(MARKER), MAGIC);
    assert_eq!(download(&mut nor, &data, [0; 32]), Err(Error::Invalid));
    nor.corrupt_header = true;
    assert_eq!(download(&mut nor, &data, digest), Err(Error::Media));
    assert_eq!(nor.word(MARKER), u32::MAX);
    nor.corrupt_header = false;
    nor.fail_marker = true;
    assert_eq!(download(&mut nor, &data, digest), Err(Error::Media));
    assert_ne!(nor.word(MARKER), MAGIC);
    nor.fail_marker = false;
    assert_eq!(download(&mut nor, &data, digest), Ok(()));
    let count = nor.mutations;
    assert_eq!(download(&mut nor, &data, digest), Err(Error::Pending));
    assert_eq!(nor.mutations, count);
    nor.check_neighbors();
}

#[derive(Clone, Copy)]
enum Cut {
    Erase(usize),
    Program(usize),
}

// Model the observed progress marker. A missing marker causes a full block
// erase and copy, even if some bytes or the whole block already match.
fn model_boot(nor: &mut Nor, cut: Option<(usize, Cut)>) -> bool {
    assert_eq!(nor.word(MARKER), MAGIC);
    assert_eq!(
        crc32(&nor.bytes[INFO as usize..INFO as usize + 44]),
        nor.word(INFO + 44)
    );
    let length = nor.word(INFO + 8);
    let plan = UpgradePlan::check(
        length,
        length as usize,
        nor.word(INFO + 4),
        nor.word(INFO + 12),
        nor.word(INFO + 16),
    )
    .unwrap();
    assert_eq!(
        crc32(&nor.bytes[STAGING.start as usize..STAGING.start as usize + length as usize]),
        nor.word(INFO + 24)
    );
    let unit = COPY_UNIT as usize;
    for (block, offset) in (0..plan.destination().len()).step_by(unit).enumerate() {
        let src = plan.staging().start as usize + offset;
        let dst = plan.destination().start as usize + offset;
        let progress = INFO + 0x100 + u32::try_from(block).unwrap() * 8;
        if nor.word(progress) == 0x5555_aaaa {
            assert_eq!(nor.bytes[dst..dst + unit], nor.bytes[src..src + unit]);
            continue;
        }
        if let Some((index, Cut::Erase(count))) = cut
            && block == index
        {
            nor.bytes[dst..dst + count].fill(0xff);
            nor.bytes[dst + count] |= 0x80;
            return false;
        }
        nor.bytes[dst..dst + unit].fill(0xff);
        if let Some((index, Cut::Program(count))) = cut
            && block == index
        {
            nor.bytes.copy_within(src..src + count, dst);
            // Program only some of the intended zero bits in the next byte.
            nor.bytes[dst + count] = nor.bytes[src + count] | 0x80;
            return false;
        }
        nor.bytes.copy_within(src..src + unit, dst);
        assert_eq!(nor.bytes[dst..dst + unit], nor.bytes[src..src + unit]);
        nor.bytes[progress as usize..progress as usize + 4]
            .copy_from_slice(&0x5555_aaaa_u32.to_le_bytes());
    }
    true
}

#[test]
fn maximum_image_survives_repeated_cuts_during_first_middle_and_last_copy() {
    let data = image(APP.len());
    let mut nor = Nor::new();
    download(&mut nor, &data, Sha256::digest(&data).into()).unwrap();
    for cut in [
        (0, Cut::Erase(73)),
        (0, Cut::Program(263)),
        (14, Cut::Program(4099)),
        (28, Cut::Erase(21)),
        (28, Cut::Program(8191)),
    ] {
        assert!(!model_boot(&mut nor, Some(cut)));
        nor.check_neighbors();
    }
    assert!(model_boot(&mut nor, None));
    assert_eq!(&nor.bytes[APP.start as usize..APP.end as usize], &data);
    nor.check_neighbors();
}
