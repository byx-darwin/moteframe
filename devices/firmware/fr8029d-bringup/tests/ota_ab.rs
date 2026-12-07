//! Layout-v2 OTA and boot journal model over a 1 MiB NOR.
#![cfg(feature = "ota-ab")]
#![allow(clippy::unwrap_used, reason = "invalid test fixtures must fail loudly")]
#![allow(
    clippy::mut_mut,
    reason = "the test medium implements the OTA and journal traits for a mutable borrow"
)]

use fr8029d_bringup::{
    boot_journal::{append, load},
    boot_policy::{BootAction, Slot},
    ota::{self, Error, Receiver, manifest},
};
use std::task::Poll;

#[path = "common/ota_ab_medium.rs"]
mod medium;
use medium::{Nor, descriptor, image, journal_span};

fn frame(op: u8, manifest: &[u8; 40], offset: Option<usize>) -> Vec<u8> {
    let mut bytes = vec![op];
    bytes.extend(&manifest[..8]);
    if let Some(offset) = offset {
        bytes.extend(u32::try_from(offset).unwrap().to_le_bytes());
    }
    bytes
}

fn send(
    rx: &mut Receiver<&mut Nor, ota::AbInstall>,
    base: usize,
    data: &[u8],
) -> Result<(), Error> {
    for (index, chunk) in data.chunks(15).enumerate() {
        let offset = u32::try_from(base + 15 * index).unwrap().to_le_bytes();
        rx.receive(&[&[2][..], &offset, chunk].concat())?;
    }
    Ok(())
}

fn run_update(running: Slot, target: Slot, confirmed: &[u8], candidate: &[u8], success: bool) {
    let mut nor = Nor::new(running, target, confirmed);
    let before = nor.bytes.clone();
    let trusted = manifest(candidate).unwrap();
    let begin = frame(1, &trusted, None);
    let start = target.physical_range().start;
    let record = load(&mut &mut nor).unwrap().unwrap();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&begin).unwrap();
        send(&mut rx, 0, &candidate[..4500]).unwrap();
        rx.suspend();
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
        assert_eq!(
            rx.receive(&frame(4, &trusted, Some(4097))),
            Err(Error::Invalid)
        );
        rx.receive(&frame(4, &trusted, Some(4096))).unwrap();
        send(&mut rx, 4096, &candidate[4096..]).unwrap();
        rx.receive(&[3]).unwrap();
    }
    let published = load(&mut &mut nor).unwrap().unwrap();
    assert_eq!(published.generation, record.generation + 1);
    let erased = nor.erases.len();
    let writes = nor.writes;
    {
        // Publication survives a lost FINISH response or a fresh receiver.
        let mut replay = Receiver::new_ab(&mut nor, running, trusted);
        replay.receive(&[3]).unwrap();
        assert_eq!(replay.receive(&begin), Err(Error::Pending));
    }
    assert_eq!((nor.erases.len(), nor.writes), (erased, writes));
    assert_eq!(
        nor.erases
            .iter()
            .filter(|&&address| address == start)
            .count(),
        1
    );
    assert_eq!(
        nor.erases
            .iter()
            .filter(|&&address| address == start + 4096)
            .count(),
        2
    );
    assert_eq!(
        nor.bytes[start as usize..start as usize + candidate.len()],
        *candidate
    );

    check_trial(
        &mut nor,
        target,
        descriptor(running, confirmed),
        candidate,
        success,
    );
    assert_reserved_bytes(&nor, target, &before);
}

fn check_trial(
    nor: &mut Nor,
    target: Slot,
    confirmed: fr8029d_bringup::boot_policy::Image,
    candidate: &[u8],
    success: bool,
) {
    let start = target.physical_range().start as usize;
    let published = load(&mut &mut *nor).unwrap().unwrap();
    let BootAction::PersistAttempt {
        state,
        trial,
        fallback,
    } = published.state.boot_action()
    else {
        panic!("download must stage a single trial");
    };
    assert_eq!(trial, descriptor(target, candidate));
    assert_eq!(fallback, confirmed);
    trial
        .verify(&nor.bytes[start..start + candidate.len()])
        .unwrap();
    let attempted = append(&mut &mut *nor, Some(published), state).unwrap();
    if success {
        let confirmed_state = attempted.state.confirm(target).unwrap();
        append(&mut &mut *nor, Some(attempted), confirmed_state).unwrap();
        assert_eq!(
            load(&mut &mut *nor).unwrap().unwrap().state.boot_action(),
            BootAction::BootConfirmed(trial)
        );
    } else {
        assert_eq!(
            load(&mut &mut *nor).unwrap().unwrap().state.boot_action(),
            BootAction::BootConfirmed(fallback)
        );
    }
}

fn assert_reserved_bytes(nor: &Nor, target: Slot, before: &[u8]) {
    // The only changed ranges are the inactive application slot and journal.
    for (offset, (&original, &after)) in before.iter().zip(&nor.bytes).enumerate() {
        let offset = u32::try_from(offset).unwrap();
        if !target.physical_range().contains(&offset) && !journal_span(offset, 1) {
            assert_eq!(after, original, "unexpected change at {offset:#x}");
        }
    }
}

#[test]
fn both_directions_can_resume_and_confirm_or_fall_back() {
    for (running, target) in [(Slot::A, Slot::B), (Slot::B, Slot::A)] {
        let confirmed = image(running, 0x54, 5120);
        let candidate = image(target, 0x6c, 5729);
        for success in [true, false] {
            run_update(running, target, &confirmed, &candidate, success);
        }
    }
}

#[cfg(feature = "ble-ota-role-switch")]
#[test]
fn role_exit_reconciles_a_suspended_download_and_the_durable_install_record() {
    use fr8029d_bringup::ota_roles::{ExitCheck, ExitError, InstallState, Phase, RoleSwitch};

    let running = Slot::A;
    let target = Slot::B;
    let confirmed = image(running, 0x44, 5120);
    let candidate = image(target, 0x6a, 5729);
    let trusted = manifest(&candidate).unwrap();
    let mut nor = Nor::new(running, target, &confirmed);
    let mut roles = RoleSwitch::maintenance();
    let initial = load(&mut &mut nor).unwrap().unwrap();
    let starting_install = InstallState::from_readback(Some(initial.state), running, true);
    assert_eq!(starting_install, InstallState::Idle);

    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &candidate[..4500]).unwrap();
        rx.suspend();
        assert_eq!(
            roles.request_central(ExitCheck {
                receiver: rx.maintenance_status(),
                install: starting_install,
                att_reply_pending: false,
            }),
            Err(ExitError::TransferActive)
        );
        assert_eq!(roles.phase(), Phase::Maintenance);
        rx.receive(&frame(4, &trusted, Some(4096))).unwrap();
        send(&mut rx, 4096, &candidate[4096..]).unwrap();
        rx.receive(&[3]).unwrap();

        // FINISH committed before the link went away or replied.
        rx.suspend();
        rx.abort();
        assert_eq!(
            roles.request_central(ExitCheck {
                receiver: rx.maintenance_status(),
                install: starting_install,
                att_reply_pending: true,
            }),
            Err(ExitError::InstallPending)
        );
    }

    // A replacement receiver has no in-memory knowledge of the install.
    let published = load(&mut &mut nor).unwrap().unwrap();
    let install = InstallState::from_readback(Some(published.state), running, true);
    let receiver = Receiver::new_ab(&mut nor, running, trusted);
    assert_eq!(
        roles.request_central(ExitCheck {
            receiver: receiver.maintenance_status(),
            install,
            att_reply_pending: false,
        }),
        Err(ExitError::InstallPending)
    );

    let BootAction::PersistAttempt { state, .. } = published.state.boot_action() else {
        panic!("published image should be offered for one trial boot");
    };
    let attempted = append(&mut &mut nor, Some(published), state).unwrap();
    assert_eq!(
        InstallState::from_readback(Some(attempted.state), target, true),
        InstallState::Uncertain
    );
    assert_eq!(
        InstallState::from_readback(Some(attempted.state), running, true),
        InstallState::Idle
    );
}

#[test]
fn incompatible_slot_and_oversized_manifest_are_rejected_without_erase() {
    let running = Slot::B;
    let target = Slot::A;
    let confirmed = image(running, 0x45, 5120);
    let mut nor = Nor::new(running, target, &confirmed);
    let wrong = image(running, 0xc2, 5120);
    let trusted = manifest(&wrong).unwrap();
    let erased = nor.erases.len();
    let writes = nor.writes;
    {
        let mut rx = Receiver::new_ab(&mut nor, target, trusted);
        assert_eq!(rx.receive(&frame(1, &trusted, None)), Err(Error::Invalid));
    }
    let mut oversized = trusted;
    oversized[..4].copy_from_slice(&(0x36001_u32).to_le_bytes());
    {
        let mut rx = Receiver::new_ab(&mut nor, running, oversized);
        assert_eq!(rx.receive(&frame(1, &oversized, None)), Err(Error::Invalid));
    }
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        assert_eq!(send(&mut rx, 0, &wrong[..256]), Err(Error::Invalid));
    }
    assert_eq!((nor.erases.len(), nor.writes), (erased, writes));
}

#[test]
fn incomplete_or_changed_payload_cannot_publish_a_trial() {
    let running = Slot::A;
    let target = Slot::B;
    let booted = image(running, 0x11, 5120);
    let data = image(target, 0xa3, 5120);
    let trusted = manifest(&data).unwrap();
    let mut bad = data.clone();
    bad[4096] ^= 1;
    let mut nor = Nor::new(running, target, &booted);
    let before = load(&mut &mut nor).unwrap().unwrap();
    for bytes in [&data[..4096], &bad[..]] {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, bytes).unwrap();
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
        assert_eq!(load(&mut &mut nor).unwrap(), Some(before));
    }
}

#[test]
fn short_window_admits_begin_but_data_waits_to_erase() {
    let running = Slot::A;
    let target = Slot::B;
    let old = image(running, 0x29, 5120);
    let data = image(target, 0x63, 400);
    let trusted = manifest(&data).unwrap();
    let mut nor = Nor::new(running, target, &old);
    let first = [&[2, 0, 0, 0, 0][..], &data[..256]].concat();
    let last = [&[2, 0, 1, 0, 0][..], &data[256..]].concat();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        assert_eq!(
            rx.poll_receive_with_budget(&frame(1, &trusted, None), |us| us <= 9_000),
            Poll::Ready(Ok(()))
        );
        assert_eq!(
            rx.poll_receive_with_budget(&first, |us| us <= 12_000),
            Poll::Pending
        );
        assert_eq!(
            rx.poll_receive_with_budget(&first, |us| us <= 28_000),
            Poll::Ready(Ok(()))
        );
        assert_eq!(
            rx.poll_receive_with_budget(&last, |us| us <= 9_000),
            Poll::Ready(Ok(()))
        );
    }
    let start = target.physical_range().start as usize;
    assert_eq!(nor.bytes[start..start + data.len()], data);
    assert_eq!(nor.erases, [target.physical_range().start]);
}

#[test]
fn final_scan_yields_before_the_journal_changes() {
    let running = Slot::A;
    let target = Slot::B;
    let old = image(running, 0x29, 5120);
    let data = image(target, 0x63, 512);
    let trusted = manifest(&data).unwrap();
    let mut nor = Nor::new(running, target, &old);
    let before = load(&mut &mut nor).unwrap().unwrap();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        assert_eq!(rx.poll_receive(&[3]), Poll::Pending);
        assert_eq!(
            rx.poll_receive_with_budget(&[3], |us| us <= 40_000),
            Poll::Pending
        );
        // A lost connection after hashing but before commit must leave the
        // confirmed journal in place.
        rx.suspend();
    }
    assert_eq!(load(&mut &mut nor).unwrap(), Some(before));
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        assert_eq!(
            rx.poll_receive_with_budget(&[3], |us| us <= 12_000),
            Poll::Pending
        );
        assert_eq!(
            rx.poll_receive_with_budget(&[3], |us| us <= 50_000),
            Poll::Ready(Ok(()))
        );
    }
    assert_eq!(
        load(&mut &mut nor).unwrap().unwrap().generation,
        before.generation + 1
    );
}

#[test]
fn finish_can_yield_before_publication_and_restart_after_suspend() {
    let running = Slot::A;
    let target = Slot::B;
    let old = image(running, 0x29, 5120);
    let data = image(target, 0x63, 81_640);
    let trusted = manifest(&data).unwrap();
    let mut nor = Nor::new(running, target, &old);
    let before = load(&mut &mut nor).unwrap().unwrap();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        assert_eq!(rx.poll_receive(&[3]), Poll::Pending);
        rx.suspend();
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
    }
    assert_eq!(load(&mut &mut nor).unwrap(), Some(before));
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        assert_eq!(rx.poll_receive(&[3]), Poll::Pending);
        rx.receive(&[3]).unwrap();
        assert_eq!(rx.poll_receive(&[3]), Poll::Pending);
        rx.receive(&[3]).unwrap();
    }
    assert_eq!(
        load(&mut &mut nor).unwrap().unwrap().generation,
        before.generation + 1
    );
}

fn check_pending_begin(running: Slot, target: Slot, length: usize) {
    let old = image(running, 0x29, 5120);
    let data = image(target, 0x63, length);
    let trusted = manifest(&data).unwrap();
    let begin = frame(1, &trusted, None);
    let mut nor = Nor::new(running, target, &old);
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&begin).unwrap();
        send(&mut rx, 0, &data).unwrap();
        rx.receive(&[3]).unwrap();
    }
    let before = nor.bytes.clone();
    let mutations = (nor.erases.len(), nor.writes);
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        assert_eq!(rx.poll_receive(&begin), Poll::Pending);
        rx.suspend();
        for _ in 0..(data.len() - 1) / 512 {
            assert_eq!(rx.poll_receive(&begin), Poll::Pending);
        }
        assert_eq!(rx.poll_receive(&begin), Poll::Ready(Err(Error::Pending)));
        rx.receive(&[3]).unwrap();
    }
    assert_eq!(nor.bytes, before);
    assert_eq!((nor.erases.len(), nor.writes), mutations);

    nor.fail_slot_read = Some(target.physical_range().start + 4096);
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        assert_eq!(rx.poll_receive(&begin), Poll::Pending);
        assert_eq!(rx.receive(&begin), Err(Error::Media));
    }
    assert_eq!(nor.bytes, before);
    assert_eq!((nor.erases.len(), nor.writes), mutations);
}

#[test]
fn pending_begin_yields_and_protects_the_published_trial() {
    check_pending_begin(Slot::A, Slot::B, 82_152);
    check_pending_begin(Slot::A, Slot::B, 216 * 1024);
    check_pending_begin(Slot::B, Slot::A, 216 * 1024);
}

#[test]
fn interrupted_journal_publication_keeps_booting_confirmed_slot() {
    let running = Slot::A;
    let target = Slot::B;
    let old = image(running, 0x93, 5120);
    let data = image(target, 0x63, 5120);
    let trusted = manifest(&data).unwrap();
    let mut nor = Nor::new(running, target, &old);
    nor.fail_journal_marker = true;
    let before = load(&mut &mut nor).unwrap().unwrap();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        assert_eq!(rx.receive(&[3]), Err(Error::Media));
    }
    assert_eq!(load(&mut &mut nor).unwrap(), Some(before));
    assert_eq!(
        before.state.boot_action(),
        BootAction::BootConfirmed(descriptor(running, &old))
    );
}

#[test]
fn corrupt_pending_slot_can_be_replaced_after_falling_back() {
    let running = Slot::B;
    let target = Slot::A;
    let old = image(running, 0x12, 5120);
    let data = image(target, 0x63, 5120);
    let trusted = manifest(&data).unwrap();
    let mut nor = Nor::new(running, target, &old);
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &data).unwrap();
        rx.receive(&[3]).unwrap();
    }
    nor.bytes[target.physical_range().start as usize + 4096] ^= 1;
    let old_pending = load(&mut &mut nor).unwrap().unwrap();
    {
        let mut rx = Receiver::new_ab(&mut nor, running, trusted);
        assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
        let begin = frame(1, &trusted, None);
        for _ in 0..data.len().div_ceil(512) {
            assert_eq!(
                rx.poll_receive_with_budget(&begin, |us| us <= 12_000),
                Poll::Pending
            );
        }
        assert_eq!(
            rx.poll_receive_with_budget(&begin, |us| us <= 40_000),
            Poll::Pending
        );
        assert_eq!(
            rx.poll_receive_with_budget(&begin, |us| us <= 50_000),
            Poll::Ready(Ok(()))
        );
    }
    let cleared = load(&mut &mut nor).unwrap().unwrap();
    assert_eq!(cleared.generation, old_pending.generation + 1);
    assert_eq!(
        cleared.state.boot_action(),
        BootAction::BootConfirmed(descriptor(running, &old))
    );
    let mut rx = Receiver::new_ab(&mut nor, running, trusted);
    rx.receive(&frame(1, &trusted, None)).unwrap();
    send(&mut rx, 0, &data).unwrap();
    rx.receive(&[3]).unwrap();
}

#[test]
#[ignore = "requires the four raw images from the ARM build matrix"]
fn built_images_upgrade_in_both_directions() {
    let dir = std::path::PathBuf::from(std::env::var_os("FR29_AB_TEST_IMAGES").unwrap());
    for runtime in ["bare", "freertos"] {
        let a = std::fs::read(dir.join(format!("{runtime}-a.bin"))).unwrap();
        let b = std::fs::read(dir.join(format!("{runtime}-b.bin"))).unwrap();
        let a_ota = std::fs::read(dir.join(format!("{runtime}-a-ota.bin"))).unwrap();
        let b_ota = std::fs::read(dir.join(format!("{runtime}-b-ota.bin"))).unwrap();
        for success in [true, false] {
            run_update(Slot::A, Slot::B, &a_ota, &b, success);
            run_update(Slot::B, Slot::A, &b_ota, &a, success);
        }
    }
}

#[test]
#[ignore = "requires the eight role and slot payloads from the ARM build matrix"]
fn built_role_images_update_and_roll_back_in_each_slot() {
    let dir = std::path::PathBuf::from(std::env::var_os("FR29_AB_TEST_IMAGES").unwrap());
    for runtime in ["bare", "freertos"] {
        for from in ["peripheral", "dual"] {
            let old_a = std::fs::read(dir.join(format!("{runtime}-a-{from}.bin"))).unwrap();
            let old_b = std::fs::read(dir.join(format!("{runtime}-b-{from}.bin"))).unwrap();
            for to in ["peripheral", "dual"] {
                let next_a = std::fs::read(dir.join(format!("{runtime}-a-{to}.bin"))).unwrap();
                let next_b = std::fs::read(dir.join(format!("{runtime}-b-{to}.bin"))).unwrap();
                for confirmed in [true, false] {
                    run_update(Slot::A, Slot::B, &old_a, &next_b, confirmed);
                    run_update(Slot::B, Slot::A, &old_b, &next_a, confirmed);
                }
            }
        }
    }
}
