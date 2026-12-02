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
fn rom_data_waits_for_erase_and_page_windows_without_advancing_the_offset() {
    use core::task::Poll;

    let data = image(5120);
    let mut nor = Nor::new();
    let mut rx = Receiver::new(&mut nor, fr8029d_bringup::ota::manifest(&data).unwrap());
    rx.receive(&begin(5120, crc32(&data))).unwrap();
    for (index, chunk) in data[..2052].chunks(57).enumerate() {
        let offset = index * 57;
        let frame = data_frame(offset, chunk);
        let window = match offset {
            0 => 0, // These first 57 bytes only enter the RAM buffer.
            228 => {
                // The first buffered page also needs a 4 KiB sector erase.
                assert_eq!(
                    rx.poll_receive_with_budget(&frame, |us| us <= 5_000),
                    Poll::Pending
                );
                28_000
            }
            1995 => {
                // At 2048 bytes this frame programs a page in the existing sector.
                assert_eq!(
                    rx.poll_receive_with_budget(&frame, |us| us <= 1_000),
                    Poll::Pending
                );
                5_000
            }
            _ => 5_000,
        };
        assert_eq!(
            rx.poll_receive_with_budget(&frame, |us| us <= window),
            Poll::Ready(Ok(()))
        );
    }
    let start = STAGING.start as usize;
    assert_eq!(nor.erased, [STAGING.start]);
    assert_eq!(nor.mutations, 9); // One erase and eight page programs.
    assert_eq!(&nor.bytes[start..start + 2048], &data[..2048]);
    assert_eq!(&nor.bytes[start + 2048..start + 2052], &[0xff; 4]);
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

#[cfg(feature = "wearable-product-ota")]
mod product_fixture {
    use moteframe_wearable_protocol::{
        business::BusinessBackend,
        endpoint::{DataQueue, Grant, Product},
        history::HistoryBackend,
    };
    pub(super) struct ProductBoard(pub(super) bool);
    impl BusinessBackend for ProductBoard {}
    impl HistoryBackend for ProductBoard {}
    impl Product for ProductBoard {
        fn end_session(&mut self) {}
        fn stop_raw_sampling(&mut self) {}
        fn discard_queued_data(&mut self, _: DataQueue) {}
        fn permitted(&self, id: &[u8; 16], grant: Grant) -> bool {
            self.0 && id == &[1; 16] && grant == Grant::Upgrade
        }
    }
}

#[cfg(feature = "wearable-product-ota")]
#[test]
fn product_write_checks_live_grant_before_every_media_access() {
    use core::task::Poll;
    use moteframe_wearable_protocol::{
        Frame, SoftwareAuth, device_proof,
        endpoint::{Endpoint, Link},
        installation_key,
    };
    use product_fixture::ProductBoard;
    let data = image(257);
    let start = begin(257, crc32(&data));
    let mut product = ProductBoard(false);
    let mut ep = Endpoint::new();
    let mut medium = Nor::new();
    {
        let mut rx = Receiver::new(&mut medium, fr8029d_bringup::ota::manifest(&data).unwrap());
        assert_eq!(
            rx.poll_product_write(&ep, &product, &start, |_| panic!("guest storage")),
            Poll::Ready(Err(Error::Invalid))
        );
        ep.update(
            &mut product,
            Link {
                encrypted: true,
                control_notify: true,
                data_notify: false,
                att_mtu: 23,
                value_limit: 20,
            },
        );
        let mut auth = SoftwareAuth::new([2; 6], [3; 16], || Ok([4; 16]));
        let key = installation_key(&[3; 16], &[2; 6], &[1; 16]);
        for (op, bytes) in [
            (1, [1; 16]),
            (2, device_proof(&key, &[2; 6], &[1; 16], &[4; 16])),
        ] {
            ep.control(
                &mut product,
                &mut auth,
                0,
                Frame::new(0, op, &bytes).unwrap().as_bytes(),
                |reply| {
                    assert_eq!(reply[2], 0);
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(
            rx.poll_product_write(&ep, &product, &start, |_| panic!("no grant")),
            Poll::Ready(Err(Error::Invalid))
        );
        product.0 = true;
        assert_eq!(
            rx.poll_product_write(&ep, &product, &start, |_| true),
            Poll::Ready(Ok(()))
        );
        for (idx, chunk) in data.chunks(15).enumerate() {
            let frame = data_frame(idx * 15, chunk);
            assert_eq!(
                rx.poll_product_write(&ep, &product, &frame, |_| true),
                Poll::Ready(Ok(()))
            );
        }
        product.0 = false;
        assert_eq!(
            rx.poll_product_write(&ep, &product, &[3], |_| panic!("revoked")),
            Poll::Ready(Err(Error::Invalid))
        );
        product.0 = true;
        assert_eq!(
            rx.poll_product_write(&ep, &product, &[3], |_| true),
            Poll::Pending
        );
        product.0 = false;
        assert_eq!(
            rx.poll_product_write(&ep, &product, &[3], |_| panic!("revoked mid-scan")),
            Poll::Ready(Err(Error::Invalid))
        );
        product.0 = true;
        while rx
            .poll_product_write(&ep, &product, &[3], |_| true)
            .map(Result::unwrap)
            .is_pending()
        {}
        ep.disconnect(&mut product);
        rx.suspend();
        assert_eq!(
            rx.poll_product_write(&ep, &product, &[3], |_| panic!("stale link")),
            Poll::Ready(Err(Error::Invalid))
        );
    }
    assert_eq!(medium.word(MARKER), MAGIC);
    medium.check_neighbors();
}

/// Log medium calls to check the actual I/O performed in each FINISH poll.
struct ObservedNor {
    nor: core::cell::RefCell<Nor>,
    reads: core::cell::Cell<usize>,
}

impl fr8029d_bringup::ota::Medium for &ObservedNor {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.reads.set(self.reads.get() + 1);
        (&mut *self.nor.borrow_mut()).read(offset, bytes)
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        (&mut *self.nor.borrow_mut()).erase(offset)
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        (&mut *self.nor.borrow_mut()).program(offset, bytes)
    }
}

#[test]
fn rom_finish_requires_a_window_for_each_bounded_step() {
    use core::task::Poll;
    let observed = ObservedNor {
        nor: core::cell::RefCell::new(Nor::new()),
        reads: core::cell::Cell::new(0),
    };
    let data = image(8192 + 257); // Requires erasing the final padding sector.
    let trusted = fr8029d_bringup::ota::manifest(&data).unwrap();
    let mut rx = Receiver::new(&observed, trusted);
    rx.receive(&begin(8449, crc32(&data))).unwrap();
    rx.receive(&data_frame(0, &data)).unwrap();

    for replay in [false, true] {
        let initial_mutations = observed.nor.borrow().mutations;
        let mut polls = 0;
        loop {
            let reads = observed.reads.get();
            let mutations = observed.nor.borrow().mutations;
            assert_eq!(rx.poll_receive_with_budget(&[3], |_| false), Poll::Pending);
            assert_eq!(observed.reads.get(), reads, "denied read window");
            assert_eq!(
                observed.nor.borrow().mutations,
                mutations,
                "denied write window"
            );
            let result = rx.poll_receive_with_budget(&[3], |us| {
                assert!((1..=28_000).contains(&us));
                true
            });
            let nor = observed.nor.borrow();
            assert!(
                observed.reads.get() - reads <= 2,
                "image scan did not yield"
            );
            assert!(
                nor.mutations - mutations <= 1,
                "multiple NOR commands in one poll"
            );
            polls += 1;
            assert!(polls < 150, "scan failed to make progress");
            if let Poll::Ready(outcome) = result {
                outcome.unwrap();
                assert_eq!(nor.word(MARKER), MAGIC);
                break;
            }
            if !replay {
                assert_ne!(nor.word(MARKER), MAGIC);
            }
        }
        assert!(polls >= 32, "64 pages need at least 32 windows");
        if replay {
            assert_eq!(observed.nor.borrow().mutations, initial_mutations);
        }
        rx.suspend();
    }
}

#[test]
fn rom_finish_reconnect_accepts_only_the_exact_published_image_without_mutation() {
    let data = image(257);
    let trusted = fr8029d_bringup::ota::manifest(&data).unwrap();
    let mut nor = Nor::new();
    download(&mut nor, &data, Sha256::digest(&data).into()).unwrap();
    let mutations = nor.mutations;
    let replay = |nor: &mut Nor, pin| {
        let result = Receiver::new(&mut *nor, pin).receive(&[3]);
        assert_eq!(nor.mutations, mutations);
        result
    };
    assert_eq!(replay(&mut nor, trusted), Ok(()));
    let mut foreign = trusted;
    foreign[8] ^= 1; // Same length and CRC, different approved SHA-256.
    assert_eq!(replay(&mut nor, foreign), Err(Error::Invalid));
    for address in [
        MARKER,
        INFO,
        INFO + 4,
        INFO + 44,
        STAGING.start + 64,
        STAGING.start + 4096,
    ] {
        nor.bytes[address as usize] ^= 1;
        assert!(
            replay(&mut nor, trusted).is_err(),
            "accepted modified {address:#x}"
        );
        nor.bytes[address as usize] ^= 1;
    }
    nor.check_neighbors();
}

#[test]
fn a_disconnect_after_the_rom_prefix_cannot_publish_or_ack_an_incomplete_record() {
    use core::task::Poll;
    let observed = ObservedNor {
        nor: core::cell::RefCell::new(Nor::new()),
        reads: core::cell::Cell::new(0),
    };
    let data = image(257);
    let pin = fr8029d_bringup::ota::manifest(&data).unwrap();
    let mut rx = Receiver::new(&observed, pin);
    rx.receive(&begin(257, crc32(&data))).unwrap();
    rx.receive(&data_frame(0, &data)).unwrap();
    for _ in 0..64 {
        assert_eq!(rx.poll_receive(&[3]), Poll::Pending);
        if observed.nor.borrow().word(INFO + 8) == 257 {
            break;
        }
    }
    assert_eq!(observed.nor.borrow().word(INFO + 8), 257);
    assert_eq!(observed.nor.borrow().word(MARKER), u32::MAX);
    let mutations = observed.nor.borrow().mutations;
    rx.suspend();
    assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
    assert_eq!(observed.nor.borrow().mutations, mutations);
    rx.receive(&resume_frame(&data, 0)).unwrap();
    rx.receive(&data_frame(0, &data)).unwrap();
    rx.receive(&[3]).unwrap();
    assert_eq!(observed.nor.borrow().word(MARKER), MAGIC);
}
