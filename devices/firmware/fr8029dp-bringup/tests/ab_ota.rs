#![cfg(feature = "ab-ota")]

use core::{ops::Range, task::Poll};
use fr8029dp_bringup::{
    ab_layout::{
        APP_OTA_DEVICE_OFFSET, APP_RELEASE_KEY_OFFSET, APP_UNIT_PROFILE_OFFSET, CLASS, FLASH_BYTES,
        IDENTITY_OFFSET, JOURNAL, LAYOUT_VERSION, OTA_DEVICE_RECORD_BYTES, OTA_DEVICE_TAG,
        RELEASE_KEY_BYTES, Slot, UNIT_PROFILE_BYTES, UNIT_PROFILE_TAG,
    },
    ab_ota::{AppBinding, BootTarget, Session, Timing, confirm_boot, provision, select_boot},
};
use moteframe_ota::{
    Error, Geometry, MaintenanceStatus, Medium, manifest,
    release::{AdmissionError, Envelope, ReleaseManifest, Role, Runtime, Target},
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};

#[test]
fn central_handoff_reads_current_signed_journal_without_mutating_nor() {
    use fr8029dp_bringup::ab_ota::verify_central_handoff;

    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::DualRole);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::Peripheral);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    let count = flash.mutation_count();
    let vtor = Slot::A.xip_start();
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Ok(())
    );
    assert_eq!(
        verify_central_handoff(&mut flash, Slot::B.xip_start(), key.verifying_key()),
        Err(Error::Invalid)
    );
    flash.fail_read = Some(JOURNAL[0].start);
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Err(Error::Media)
    );
    flash.fail_read = None;
    let identity = Slot::A.range().start + IDENTITY_OFFSET as u32;
    flash.fail_read = Some(identity);
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Err(Error::Media)
    );
    flash.fail_read = None;
    assert_eq!(flash.mutation_count(), count);

    {
        let mut session = DpSession::open(&mut flash, vtor, key.verifying_key()).unwrap();
        transfer(&mut session, &next, &proof);
        drive(&mut session, &[3]).unwrap();
    }
    let count = flash.mutation_count();
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Err(Error::Pending)
    );
    assert_eq!(flash.mutation_count(), count);
}

#[test]
fn central_handoff_requires_the_linked_role_and_verified_release_identity() {
    use fr8029dp_bringup::ab_ota::verify_central_handoff;

    let key = signer();
    let vtor = Slot::A.xip_start();
    let peripheral = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let old = image(peripheral, 16);
    let mut flash = Nor::started(&old, peripheral, &sign(&key, peripheral, 16, &old), &key);
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Err(Error::Invalid)
    );

    let dual = target(Slot::A, Runtime::BareMetal, Role::DualRole);
    let old = image(dual, 16);
    let mut flash = Nor::started(&old, dual, &sign(&key, dual, 16, &old), &key);
    let count = flash.mutation_count();
    let other_key = SigningKey::from_slice(&[9; 32]).unwrap();
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, other_key.verifying_key()),
        Err(Error::Invalid)
    );
    flash.bytes[Slot::A.range().start as usize + IDENTITY_OFFSET + 12] ^= 1;
    assert_eq!(
        verify_central_handoff(&mut flash, vtor, key.verifying_key()),
        Err(Error::Invalid)
    );
    assert_eq!(flash.mutation_count(), count);
}

#[test]
fn an_offer_with_an_unacknowledged_att_reply_cannot_open_the_next_connection() {
    use fr8029dp_bringup::ab_ota::wire::{OtaLink, Reply};
    let key = signer();
    let installed = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::DualRole);
    let old = image(installed, 16);
    let new = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &new);
    let mut flash = Nor::started(&old, installed, &sign(&key, installed, 16, &old), &key);
    let count = flash.mutation_count();
    {
        let session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        let mut wire = OtaLink::new(session);
        let send_proof = |wire: &mut OtaLink<'_, _, _>, op| {
            let mut result = Reply::Rejected;
            for (index, part) in proof.encode().chunks(18).enumerate() {
                let value = [&[op, (index * 18) as u8], part].concat();
                let Poll::Ready(reply) = wire.poll_write(&value, |_| false) else {
                    panic!("proof fragments never access flash");
                };
                result = reply;
            }
            result
        };
        assert_eq!(send_proof(&mut wire, 5), Reply::Accepted);
        wire.disconnected();
        assert_eq!(wire.verify_while_idle(), Ok(false));
        assert_eq!(send_proof(&mut wire, 6), Reply::Rejected);
        assert_eq!(
            wire.poll_write(&begin(&new), |_| true),
            Poll::Ready(Reply::Rejected)
        );
        assert_eq!(send_proof(&mut wire, 5), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[5], Reply::Accepted));
        assert_eq!(wire.verify_while_idle(), Ok(false));
        wire.disconnected();
        assert_eq!(wire.verify_while_idle(), Ok(true));
        assert!(wire.waiting_for_resume());
        assert!(
            !wire.can_leave(),
            "an accepted offer owns maintenance before BEGIN"
        );
        wire.disconnected();
        assert!(!wire.can_leave(), "another disconnect still allows replay");
        let replay_prefix = [&[6, 0], &proof.encode()[..18]].concat();
        assert_eq!(
            wire.poll_write(&replay_prefix, |_| false),
            Poll::Ready(Reply::Accepted)
        );
        assert!(!wire.waiting_for_resume(), "a partial replay owns the link");
        wire.disconnected();
        assert!(wire.waiting_for_resume());
        assert_eq!(send_proof(&mut wire, 6), Reply::Accepted);
        assert!(!wire.can_leave(), "a replayed offer still owns maintenance");
        assert!(
            !wire.abort_suspended(),
            "a replay admitted on this link cannot be canceled"
        );
        assert_eq!(
            wire.poll_write(&begin(&new), |_| true),
            Poll::Ready(Reply::Accepted)
        );
    }
    assert_eq!(flash.mutation_count(), count);
}

#[test]
fn cancelling_a_verified_offer_requires_a_new_offer_before_begin() {
    use fr8029dp_bringup::ab_ota::wire::{OtaLink, Reply};
    let key = signer();
    let installed = target(Slot::A, Runtime::BareMetal, Role::DualRole);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::Peripheral);
    let old = image(installed, 16);
    let new = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &new);
    let mut invalid = proof.encode();
    invalid[moteframe_ota::release::MANIFEST_BYTES] ^= 1;
    let mut flash = Nor::started(&old, installed, &sign(&key, installed, 16, &old), &key);
    let count = flash.mutation_count();
    {
        let session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        let mut wire = OtaLink::new(session);
        let send = |wire: &mut OtaLink<'_, _, _>, op, proof: &[u8]| {
            let mut result = Reply::Rejected;
            for (index, part) in proof.chunks(18).enumerate() {
                let value = [&[op, (index * 18) as u8], part].concat();
                let Poll::Ready(reply) = wire.poll_write(&value, |_| false) else {
                    panic!("proof fragments never access flash");
                };
                result = reply;
            }
            result
        };
        assert_eq!(send(&mut wire, 5, &invalid), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[5], Reply::Accepted));
        wire.disconnected();
        assert!(matches!(
            wire.verify_while_idle(),
            Err(AdmissionError::Signature)
        ));
        assert!(wire.can_leave());
        assert!(!wire.abort_suspended());

        assert_eq!(send(&mut wire, 5, &proof.encode()), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[5], Reply::Accepted));
        wire.disconnected();
        assert_eq!(wire.verify_while_idle(), Ok(true));
        assert!(
            wire.abort_suspended(),
            "the local user can cancel before BEGIN"
        );
        assert!(wire.can_leave());
        assert_eq!(send(&mut wire, 6, &proof.encode()), Reply::Rejected);
        assert_eq!(
            wire.poll_write(&begin(&new), |_| true),
            Poll::Ready(Reply::Rejected)
        );

        assert_eq!(send(&mut wire, 5, &proof.encode()), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[5], Reply::Accepted));
        wire.disconnected();
        assert_eq!(wire.verify_while_idle(), Ok(true));
        assert_eq!(send(&mut wire, 6, &proof.encode()), Reply::Accepted);
        assert_eq!(
            wire.poll_write(&begin(&new), |_| true),
            Poll::Ready(Reply::Accepted)
        );
        assert_eq!(wire.status(), MaintenanceStatus::Receiving);
        assert!(!wire.waiting_for_resume());
        wire.disconnected();
        assert!(wire.waiting_for_resume());
        assert!(wire.abort_suspended());
        assert!(!wire.waiting_for_resume());
    }
    assert_eq!(flash.mutation_count(), count);
}

#[test]
fn finish_restarts_only_after_its_reply_and_the_connection_retire() {
    use fr8029dp_bringup::ab_ota::wire::{OtaLink, Reply};
    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::DualRole);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    {
        let mut session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        transfer(&mut session, &next, &proof);
        let mut wire = OtaLink::new(session);
        let finish = |wire: &mut OtaLink<'_, _, _>| {
            for _ in 0..4096 {
                if let Poll::Ready(reply) = wire.poll_write(&[3], |_| true) {
                    return reply;
                }
            }
            panic!("finish did not complete")
        };
        assert_eq!(finish(&mut wire), Reply::Accepted);
        assert!(!wire.restart_ready());
        assert!(!wire.waiting_for_resume());
        assert!(!wire.reply_acknowledged(&[2], Reply::Accepted));
        assert!(!wire.reply_acknowledged(&[3], Reply::Rejected));
        wire.disconnected();
        assert!(!wire.restart_ready());
        assert!(!wire.reply_acknowledged(&[3], Reply::Accepted));
        assert!(!wire.can_leave());
        for (index, part) in proof.encode().chunks(18).enumerate() {
            let frame = [&[6, (index * 18) as u8], part].concat();
            assert_eq!(
                wire.poll_write(&frame, |_| true),
                Poll::Ready(Reply::Accepted)
            );
        }
        assert_eq!(finish(&mut wire), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[3], Reply::Accepted));
        assert!(!wire.restart_ready());
        wire.disconnected();
        assert!(wire.restart_ready());
        assert!(!wire.can_leave());
    }
    assert_eq!(
        flash
            .record()
            .into_iter()
            .filter(|&phase| phase == 1)
            .count(),
        1
    );
}

#[test]
fn durable_finish_replays_after_uncertain_commit_or_session_loss() {
    use fr8029dp_bringup::ab_ota::wire::{OtaLink, Reply};
    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::DualRole);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let alternate = sign(&key, candidate, 18, &next);
    let finish = |wire: &mut OtaLink<'_, _, _>| {
        for _ in 0..4096 {
            if let Poll::Ready(reply) = wire.poll_write(&[3], |_| true) {
                return reply;
            }
        }
        panic!("FINISH did not complete")
    };
    let replay_finish = |wire: &mut OtaLink<'_, _, _>| {
        assert!(!wire.can_leave());
        for (index, part) in proof.encode().chunks(18).enumerate() {
            let frame = [&[6, (index * 18) as u8], part].concat();
            assert_eq!(
                wire.poll_write(&frame, |_| true),
                Poll::Ready(Reply::Accepted)
            );
        }
        assert_eq!(
            wire.poll_write(&begin(&next), |_| true),
            Poll::Ready(Reply::Rejected)
        );
        assert_eq!(finish(wire), Reply::Accepted);
        assert!(wire.reply_acknowledged(&[3], Reply::Accepted));
        wire.disconnected();
        assert!(wire.restart_ready());
    };
    for recreate in [false, true] {
        let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
        flash.cut_marker = Some(8);
        {
            let mut session =
                DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
            transfer(&mut session, &next, &proof);
            let mut wire = OtaLink::new(session);
            assert_eq!(finish(&mut wire), Reply::Retry);
            wire.disconnected();
            assert!(
                !wire.waiting_for_resume(),
                "ambiguous media still owns maintenance"
            );
            if !recreate {
                replay_finish(&mut wire);
            }
        }
        if recreate {
            let count = flash.mutation_count();
            {
                let mut open =
                    DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
                assert_eq!(open.status(), MaintenanceStatus::InstallPending);
                assert_eq!(open.prepare(&alternate), Err(AdmissionError::TransferBound));
                assert!(!open.abort_suspended());
                replay_finish(&mut OtaLink::new(open));
            }
            assert_eq!(flash.mutation_count(), count);
        }
        assert_eq!(
            flash
                .record()
                .into_iter()
                .filter(|&phase| phase == 1)
                .count(),
            1
        );
    }
}

#[test]
fn trial_confirmation_disarms_only_after_a_verified_durable_commit() {
    use fr8029dp_bringup::ab_ota::{BootError, finish_boot_trial};
    let key = signer();
    let current = target(Slot::B, Runtime::FreeRtos, Role::Peripheral);
    let candidate = target(Slot::A, Runtime::FreeRtos, Role::DualRole);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    {
        let mut session =
            DpSession::open(&mut flash, Slot::B.xip_start(), key.verifying_key()).unwrap();
        transfer(&mut session, &next, &proof);
        drive(&mut session, &[3]).unwrap();
    }
    let finish = |flash: &mut Nor, slot: Slot| {
        finish_boot_trial(flash, key.verifying_key(), slot.xip_start(), || {
            panic!("unexpected disarm")
        })
    };
    let count = flash.mutation_count();
    assert_eq!(
        finish(&mut flash, Slot::A),
        Err(BootError::Update(Error::Invalid))
    );
    assert_eq!(flash.mutation_count(), count);
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Trial(Slot::A))
    );
    assert_eq!(
        finish(&mut flash, Slot::B),
        Err(BootError::Update(Error::Invalid))
    );
    flash.cut_marker = Some(7);
    assert_eq!(
        finish(&mut flash, Slot::A),
        Err(BootError::Update(Error::Media))
    );
    assert_eq!(
        finish_boot_trial(&mut flash, key.verifying_key(), Slot::A.xip_start(), || {
            false
        }),
        Err(BootError::Watchdog)
    );
    assert_eq!(
        finish_boot_trial(&mut flash, key.verifying_key(), Slot::A.xip_start(), || {
            false
        }),
        Err(BootError::Watchdog)
    );
    assert_eq!(
        finish_boot_trial(&mut flash, key.verifying_key(), Slot::A.xip_start(), || {
            true
        }),
        Ok(false)
    );
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Confirmed(Slot::A))
    );
}

#[test]
fn only_a_verified_trial_runs_the_board_check_before_confirmation() {
    use core::cell::Cell;
    use fr8029dp_bringup::ab_ota::{BootError, finish_boot_trial_checked};

    for (active, next, runtime) in [
        (Slot::A, Slot::B, Runtime::BareMetal),
        (Slot::B, Slot::A, Runtime::FreeRtos),
    ] {
        for passes in [false, true] {
            let key = signer();
            let current = target(active, runtime, Role::Peripheral);
            let candidate = target(next, runtime, Role::DualRole);
            let old_image = image(current, 16);
            let new_image = image(candidate, 17);
            let proof = sign(&key, candidate, 17, &new_image);
            let mut flash = Nor::started(
                &old_image,
                current,
                &sign(&key, current, 16, &old_image),
                &key,
            );
            {
                let mut session =
                    DpSession::open(&mut flash, active.xip_start(), key.verifying_key()).unwrap();
                transfer(&mut session, &new_image, &proof);
                drive(&mut session, &[3]).unwrap();
            }
            assert_eq!(
                finish_boot_trial_checked(
                    &mut flash,
                    key.verifying_key(),
                    active.xip_start(),
                    || panic!("pending case must allow the confirmed slot to provide maintenance"),
                    || true
                ),
                Ok(false)
            );
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Trial(next))
            );
            let damaged = next.range().start as usize + SIZE - 2;
            flash.bytes[damaged] ^= 1;
            let count = flash.mutation_count();
            assert_eq!(
                finish_boot_trial_checked(
                    &mut flash,
                    key.verifying_key(),
                    next.xip_start(),
                    || panic!("the signed image must pass before board I/O"),
                    || panic!("corrupt candidate must leave watchdog armed")
                ),
                Err(BootError::Update(Error::Invalid))
            );
            assert_eq!(flash.mutation_count(), count);
            flash.bytes[damaged] ^= 1;

            let before = flash.bytes.clone();
            let stage = Cell::new(0);
            assert_eq!(
                finish_boot_trial_checked(
                    &mut flash,
                    key.verifying_key(),
                    next.xip_start(),
                    || {
                        assert_eq!(stage.replace(1), 0);
                        passes
                    },
                    || {
                        assert!(passes);
                        assert_eq!(stage.replace(2), 1);
                        true
                    }
                ),
                if passes {
                    Ok(true)
                } else {
                    Err(BootError::SelfTest)
                }
            );
            assert_eq!(stage.get(), if passes { 2 } else { 1 });
            if passes {
                assert!(flash.mutation_count() > count);
            } else {
                assert_eq!(flash.mutation_count(), count);
                assert_eq!(flash.bytes, before);
            }
            let confirmed = if passes { next } else { active };
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Confirmed(confirmed))
            );
            let count = flash.mutation_count();
            assert_eq!(
                finish_boot_trial_checked(
                    &mut flash,
                    key.verifying_key(),
                    confirmed.xip_start(),
                    || panic!("a stable slot must not run the trial-only gate"),
                    || true
                ),
                Ok(false)
            );
            assert_eq!(flash.mutation_count(), count);
        }
    }
}

#[test]
fn valid_signatures_do_not_publish_a_candidate_built_for_another_unit() {
    let key = signer();
    let public = key.verifying_key().to_sec1_point(false);
    let other_key = SigningKey::from_slice(&[9; 32]).unwrap();
    let other_public = other_key.verifying_key().to_sec1_point(false);
    let mut unit = [0x5a; UNIT_PROFILE_BYTES];
    unit[..4].copy_from_slice(&UNIT_PROFILE_TAG);
    unit[4..14].copy_from_slice(&[0x67, 0x45, 0x23, 0x01, 1, 2, 3, 4, 5, 0xc6]);
    let mut other_unit = unit;
    other_unit[14] ^= 1;
    let release_key = APP_RELEASE_KEY_OFFSET..APP_RELEASE_KEY_OFFSET + RELEASE_KEY_BYTES;
    let unit_profile = APP_UNIT_PROFILE_OFFSET..APP_UNIT_PROFILE_OFFSET + UNIT_PROFILE_BYTES;
    let device_record = APP_OTA_DEVICE_OFFSET..APP_OTA_DEVICE_OFFSET + OTA_DEVICE_RECORD_BYTES;
    let mut device = [0; OTA_DEVICE_RECORD_BYTES];
    device[..4].copy_from_slice(&OTA_DEVICE_TAG);
    device[4..].copy_from_slice(&0x0123_4567_89ab_cdef_u64.to_be_bytes());

    for (from, runtime, old_role, new_role) in [
        (
            Slot::A,
            Runtime::BareMetal,
            Role::Peripheral,
            Role::DualRole,
        ),
        (Slot::B, Runtime::FreeRtos, Role::DualRole, Role::Peripheral),
    ] {
        let to = from.other();
        let old = target(from, runtime, old_role);
        let next = target(to, runtime, new_role);
        let mut old_image = image(old, 16);
        old_image[release_key.clone()].copy_from_slice(public.as_bytes());
        old_image[unit_profile.clone()].copy_from_slice(&unit);
        old_image[device_record.clone()].copy_from_slice(&device);
        let mut correct = image(next, 17);
        correct[release_key.clone()].copy_from_slice(public.as_bytes());
        correct[unit_profile.clone()].copy_from_slice(&unit);
        correct[device_record.clone()].copy_from_slice(&device);

        let mut wrong_key = correct.clone();
        wrong_key[release_key.clone()].copy_from_slice(other_public.as_bytes());
        let mut wrong_trim = correct.clone();
        wrong_trim[unit_profile.clone()].copy_from_slice(&other_unit);
        let mut missing_profile = correct.clone();
        missing_profile[unit_profile.clone()].fill(0);
        let mut wrong_device = correct.clone();
        wrong_device[device_record.end - 1] ^= 1;
        let mut missing_device = correct.clone();
        missing_device[device_record.clone()].fill(0);

        let mut flash = Nor::started(&old_image, old, &sign(&key, old, 16, &old_image), &key);
        let backup = flash.bytes.clone();
        let binding = AppBinding::new(public.as_bytes().try_into().unwrap(), Some(&unit))
            .with_ota_device(&device);
        for rejected in [
            &wrong_key,
            &wrong_trim,
            &missing_profile,
            &wrong_device,
            &missing_device,
        ] {
            let proof = sign(&key, next, 17, rejected);
            {
                let mut session = DpSession::open_with_binding(
                    &mut flash,
                    from.xip_start(),
                    key.verifying_key(),
                    Some(binding),
                )
                .unwrap();
                transfer(&mut session, rejected, &proof);
                assert_eq!(drive(&mut session, &[3]), Err(Error::Invalid));
                assert_eq!(drive(&mut session, &[3]), Err(Error::Invalid));
            }
            assert!(
                JOURNAL
                    .iter()
                    .all(|range| flash.bytes[span(range.clone())] == backup[span(range.clone())])
            );
            assert_retained(&flash, &backup, to);
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Confirmed(from))
            );
        }
        {
            let proof = sign(&key, next, 17, &correct);
            let wrong_proof = sign(&key, next, 17, &wrong_device);
            let mut session = DpSession::open_with_binding(
                &mut flash,
                from.xip_start(),
                key.verifying_key(),
                Some(binding),
            )
            .unwrap();
            transfer(&mut session, &wrong_device, &wrong_proof);
            assert_eq!(drive(&mut session, &[3]), Err(Error::Invalid));
            session.suspend();
            transfer(&mut session, &correct, &proof);
            drive(&mut session, &[3]).unwrap();
            drive(&mut session, &[3]).unwrap();
        }
        assert_eq!(
            select_boot(&mut flash, key.verifying_key()),
            Ok(BootTarget::Trial(to))
        );
        confirm_boot(&mut flash, key.verifying_key(), to.xip_start()).unwrap();
        assert_eq!(
            select_boot(&mut flash, key.verifying_key()),
            Ok(BootTarget::Confirmed(to))
        );
        assert_retained(&flash, &backup, to);
    }
}

const SECTOR: usize = 4096;
const PAGE: usize = 256;
const SIZE: usize = 9001;

struct ModelTiming;

impl Geometry for ModelTiming {
    const ERASE_BYTES: u32 = SECTOR as u32;
    const CHECKPOINT_BYTES: u32 = SECTOR as u32;
    const ERASE_US: u32 = 60_000;
    const PROGRAM_US: u32 = 2_500;
}

impl Timing for ModelTiming {
    const SCAN_US: u32 = 4_000;
    const JOURNAL_READ_US: u32 = 5_000;
    const JOURNAL_APPEND_US: u32 = 80_000;
}

type DpSession<'a> = Session<'a, Nor, ModelTiming>;

#[derive(Clone)]
struct Nor {
    bytes: Vec<u8>,
    writes: usize,
    erases: Vec<u32>,
    cut_marker: Option<usize>,
    fail_read: Option<u32>,
}

fn span(range: Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

impl Nor {
    fn started(payload: &[u8], target: Target, proof: &Envelope, key: &SigningKey) -> Self {
        let mut bytes = vec![0xa5; FLASH_BYTES as usize];
        let app = span(slot(target).range());
        bytes[app.clone()].fill(0xff);
        bytes[app.start..app.start + payload.len()].copy_from_slice(payload);
        for region in JOURNAL {
            bytes[span(region)].fill(0xff);
        }
        let mut flash = Self {
            bytes,
            writes: 0,
            erases: Vec::new(),
            cut_marker: None,
            fail_read: None,
        };
        let runtime = match target.runtime {
            Runtime::BareMetal => fr8029dp_bringup::ab_layout::Runtime::BareMetal,
            Runtime::FreeRtos => fr8029dp_bringup::ab_layout::Runtime::FreeRtos,
        };
        provision(
            &mut flash,
            key.verifying_key(),
            slot(target),
            runtime,
            proof,
        )
        .unwrap();
        flash
    }

    fn mutation_count(&self) -> usize {
        self.writes + self.erases.len()
    }

    fn record(&self) -> [u8; 2] {
        JOURNAL.map(|r| self.bytes[(r.start + 9) as usize])
    }
}

impl Medium for Nor {
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Error> {
        if self.fail_read == Some(offset) {
            return Err(Error::Media);
        }
        out.copy_from_slice(&self.bytes[offset as usize..][..out.len()]);
        Ok(())
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        assert_eq!(offset as usize % SECTOR, 0);
        self.bytes[offset as usize..][..SECTOR].fill(0xff);
        self.erases.push(offset);
        Ok(())
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        assert!(!bytes.is_empty() && offset as usize % PAGE + bytes.len() <= PAGE);
        let cut = if offset as usize % SECTOR == PAGE && bytes.len() == 8 {
            self.cut_marker.take()
        } else {
            None
        };
        let length = cut.unwrap_or(bytes.len());
        for (cell, value) in self.bytes[offset as usize..][..length]
            .iter_mut()
            .zip(bytes)
        {
            assert_eq!(*cell & *value, *value);
            *cell &= *value;
        }
        self.writes += 1;
        if cut.is_some() {
            Err(Error::Media)
        } else {
            Ok(())
        }
    }
}

fn slot(target: Target) -> Slot {
    match target.slot {
        1 => Slot::A,
        2 => Slot::B,
        _ => panic!("board slot"),
    }
}

const fn target(slot: Slot, runtime: Runtime, role: Role) -> Target {
    Target {
        class: CLASS,
        layout: LAYOUT_VERSION,
        runtime,
        role,
        slot: slot as u8,
    }
}

fn image(target: Target, release: u32) -> Vec<u8> {
    let mut payload = vec![0x29; SIZE];
    payload[..4].copy_from_slice(&0x2000_7000_u32.to_le_bytes());
    payload[4..8].copy_from_slice(&(slot(target).xip_start() + 513).to_le_bytes());
    let header = &mut payload[IDENTITY_OFFSET..][..32];
    header.fill(0);
    header[..4].copy_from_slice(b"DPAB");
    header[4..6].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    header[6] = target.runtime as u8;
    header[7] = target.role as u8;
    header[8] = target.slot;
    header[12..16].copy_from_slice(&release.to_le_bytes());
    header[16..].copy_from_slice(&CLASS);
    payload
}

fn sign(key: &SigningKey, target: Target, release: u32, payload: &[u8]) -> Envelope {
    let body = ReleaseManifest::new(target, release, manifest(payload).unwrap())
        .unwrap()
        .encode();
    sign_body(key, body)
}

fn sign_body(key: &SigningKey, body: [u8; 72]) -> Envelope {
    let signature: Signature = key.sign(&body);
    Envelope::new(body, signature.to_bytes().into())
}

fn signer() -> SigningKey {
    SigningKey::from_slice(&[7; 32]).unwrap()
}

fn begin(payload: &[u8]) -> Vec<u8> {
    [&[1][..], &manifest(payload).unwrap()[..8]].concat()
}

fn resume(payload: &[u8], offset: u32) -> Vec<u8> {
    [
        &[4][..],
        &manifest(payload).unwrap()[..8],
        &offset.to_le_bytes(),
    ]
    .concat()
}

fn send_data(
    session: &mut DpSession<'_>,
    bytes: &[u8],
    from: usize,
    to: usize,
) -> Result<(), Error> {
    for (index, chunk) in bytes[from..to].chunks(15).enumerate() {
        let offset = u32::try_from(from + index * 15).unwrap().to_le_bytes();
        let mut frame = [0; 20];
        frame[0] = 2;
        frame[1..5].copy_from_slice(&offset);
        frame[5..5 + chunk.len()].copy_from_slice(chunk);
        drive(session, &frame[..5 + chunk.len()])?;
    }
    Ok(())
}

fn drive(session: &mut DpSession<'_>, frame: &[u8]) -> Result<(), Error> {
    for _ in 0..4096 {
        if let Poll::Ready(result) = session.poll_write(frame, |_| true) {
            return result;
        }
    }
    panic!("bounded operation did not complete")
}

fn transfer(session: &mut DpSession<'_>, payload: &[u8], proof: &Envelope) {
    session.prepare(proof).unwrap();
    let begin_frame = begin(payload);
    assert_eq!(drive(session, &begin_frame), Err(Error::Invalid));
    session.admit_prepared(proof).unwrap();
    assert_eq!(session.poll_write(&begin_frame, |_| false), Poll::Pending);
    drive(session, &begin_frame).unwrap();
    send_data(session, payload, 0, 4500).unwrap();
    session.suspend();
    assert_eq!(session.status(), MaintenanceStatus::Suspended);
    let resume_frame = resume(payload, SECTOR as u32);
    assert_eq!(drive(session, &resume_frame), Err(Error::Invalid));
    session.admit_prepared(proof).unwrap();
    drive(session, &resume_frame).unwrap();
    send_data(session, payload, SECTOR, payload.len()).unwrap();
    assert_eq!(session.poll_write(&[3], |_| false), Poll::Pending);
}

fn assert_retained(flash: &Nor, before: &[u8], to: Slot) {
    let allowed = to.range();
    for (index, (&old, &new)) in before.iter().zip(&flash.bytes).enumerate() {
        let at = index as u32;
        if !allowed.contains(&at) && JOURNAL.iter().all(|region| !region.contains(&at)) {
            assert_eq!(old, new, "outside permitted regions at {at:#x}");
        }
    }
}

fn cycle(
    old: &[u8],
    next: &[u8],
    from: Target,
    to: Target,
    envelopes: [&Envelope; 2],
    confirm: bool,
) {
    let key = signer();
    let running = slot(from);
    let candidate = slot(to);
    let mut flash = Nor::started(old, from, envelopes[0], &key);
    let before = flash.bytes.clone();
    {
        let unit = &old[APP_UNIT_PROFILE_OFFSET..][..UNIT_PROFILE_BYTES];
        let device = &old[APP_OTA_DEVICE_OFFSET..][..OTA_DEVICE_RECORD_BYTES];
        let unit = unit.starts_with(&UNIT_PROFILE_TAG).then_some(unit);
        let device = device.starts_with(&OTA_DEVICE_TAG).then_some(device);
        let binding = (unit.is_some() || device.is_some()).then(|| {
            let release_key = &old[APP_RELEASE_KEY_OFFSET..][..RELEASE_KEY_BYTES];
            let binding = AppBinding::new(
                release_key.try_into().unwrap(),
                unit.map(|unit| unit.try_into().unwrap()),
            );
            match device {
                Some(device) => binding.with_ota_device(device.try_into().unwrap()),
                None => binding,
            }
        });
        let mut session = DpSession::open_with_binding(
            &mut flash,
            running.xip_start(),
            key.verifying_key(),
            binding,
        )
        .unwrap();
        let confirmed = session.target_info();
        assert_eq!(confirmed[0], 1);
        assert_eq!(confirmed[1..3], LAYOUT_VERSION.to_le_bytes());
        assert_eq!(
            confirmed[3..6],
            [from.runtime as u8, from.role as u8, from.slot]
        );
        assert_eq!(confirmed[6..], envelopes[0].encode()[28..32]);
        transfer(&mut session, next, envelopes[1]);
        drive(&mut session, &[3]).unwrap();
        assert_eq!(session.status(), MaintenanceStatus::InstallPending);
        assert_eq!(session.target_info(), confirmed);
        session.suspend();
        session.admit_prepared(envelopes[1]).unwrap();
        drive(&mut session, &[3]).unwrap();
    }
    assert_eq!(
        flash
            .record()
            .into_iter()
            .filter(|&phase| phase == 1)
            .count(),
        1
    );
    assert_eq!(
        confirm_boot(&mut flash, key.verifying_key(), candidate.xip_start()),
        Err(Error::Invalid)
    );
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Trial(candidate))
    );
    let expected = if confirm {
        confirm_boot(&mut flash, key.verifying_key(), candidate.xip_start()).unwrap();
        let count = flash.mutation_count();
        confirm_boot(&mut flash, key.verifying_key(), candidate.xip_start()).unwrap();
        assert_eq!(count, flash.mutation_count());
        candidate
    } else {
        running
    };
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Confirmed(expected))
    );
    let at = candidate.range().start as usize;
    assert_eq!(&flash.bytes[at..at + next.len()], next);
    assert_retained(&flash, &before, candidate);
}

#[test]
fn signed_ab_reconnects_confirms_and_falls_back() {
    let key = signer();
    for from in [Slot::A, Slot::B] {
        let current = target(from, Runtime::BareMetal, Role::DualRole);
        let candidate = target(from.other(), Runtime::BareMetal, Role::Peripheral);
        let old = image(current, 16);
        let next = image(candidate, 17);
        let confirmed = sign(&key, current, 16, &old);
        let trial = sign(&key, candidate, 17, &next);
        for confirm in [false, true] {
            cycle(
                &old,
                &next,
                current,
                candidate,
                [&confirmed, &trial],
                confirm,
            );
        }
    }
}

#[cfg(feature = "ab-tools")]
#[test]
fn rollback_readback_requires_an_attempt_of_the_signed_candidate() {
    use fr8029dp_bringup::ab_ota::inspect_rollback;
    use moteframe_ota::release::MANIFEST_BYTES;

    let key = signer();
    for (running, runtime) in [(Slot::A, Runtime::BareMetal), (Slot::B, Runtime::FreeRtos)] {
        let to = running.other();
        let current = target(running, runtime, Role::DualRole);
        let candidate = target(to, runtime, Role::Peripheral);
        let old = image(current, 16);
        let next = image(candidate, 17);
        let old_proof = sign(&key, current, 16, &old);
        let proof = sign(&key, candidate, 17, &next);
        let envelope = proof.encode();
        let expected = envelope[..MANIFEST_BYTES].try_into().unwrap();
        let mut before = Nor::started(&old, current, &old_proof, &key);
        let mut pending = before.clone();
        {
            let mut session =
                DpSession::open(&mut pending, running.xip_start(), key.verifying_key()).unwrap();
            transfer(&mut session, &next, &proof);
            drive(&mut session, &[3]).unwrap();
        }
        let mut attempted = pending.clone();
        assert_eq!(
            select_boot(&mut attempted, key.verifying_key()),
            Ok(BootTarget::Trial(to))
        );
        let mut restored = attempted.clone();
        assert_eq!(
            select_boot(&mut restored, key.verifying_key()),
            Ok(BootTarget::Confirmed(running))
        );

        let run = |before: &mut Nor,
                   attempted: &mut Nor,
                   after: &mut Nor,
                   expected: &[u8; MANIFEST_BYTES]| {
            inspect_rollback(
                before,
                attempted,
                after,
                running,
                expected,
                key.verifying_key(),
            )
        };
        let writes = (
            before.mutation_count(),
            attempted.mutation_count(),
            restored.mutation_count(),
        );
        assert_eq!(
            run(&mut before, &mut attempted, &mut restored, expected),
            Ok(())
        );
        assert_eq!(
            writes,
            (
                before.mutation_count(),
                attempted.mutation_count(),
                restored.mutation_count()
            )
        );
        assert!(run(&mut before, &mut pending, &mut restored, expected).is_err());
        let mut unchanged = before.clone();
        assert!(run(&mut before, &mut attempted, &mut unchanged, expected).is_err());
        assert!(
            run(
                &mut before,
                &mut attempted,
                &mut restored,
                old_proof.encode()[..MANIFEST_BYTES].try_into().unwrap()
            )
            .is_err()
        );

        let mut corrupt = restored.clone();
        corrupt.bytes[to.range().start as usize + next.len() - 1] ^= 1;
        assert!(run(&mut before, &mut attempted, &mut corrupt, expected).is_err());

        let mut confirmed = attempted.clone();
        confirm_boot(&mut confirmed, key.verifying_key(), to.xip_start()).unwrap();
        assert!(run(&mut before, &mut attempted, &mut confirmed, expected).is_err());
    }
}

#[test]
fn rejects_wrong_signature_slot_runtime_sequence_and_vectors_before_writes() {
    let key = signer();
    let unrelated = SigningKey::from_slice(&[9; 32]).unwrap();
    let current = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::DualRole);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    let count = flash.mutation_count();
    {
        let mut session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        let wrong_slot = sign(
            &key,
            Target {
                slot: 1,
                ..candidate
            },
            17,
            &next,
        );
        let wrong_runtime = sign(
            &key,
            Target {
                runtime: Runtime::FreeRtos,
                ..candidate
            },
            17,
            &next,
        );
        let old_layout = sign(
            &key,
            Target {
                layout: 1,
                ..candidate
            },
            17,
            &next,
        );
        let stale = sign(&key, candidate, 16, &next);
        let foreign = sign(&unrelated, candidate, 17, &next);
        for (proof, error) in [
            (wrong_slot, AdmissionError::Target),
            (wrong_runtime, AdmissionError::Target),
            (old_layout, AdmissionError::Target),
            (stale, AdmissionError::Sequence),
            (foreign, AdmissionError::Signature),
        ] {
            assert_eq!(session.prepare(&proof), Err(error));
            assert_eq!(drive(&mut session, &begin(&next)), Err(Error::Invalid));
        }
        let mut wrong_entry = next.clone();
        wrong_entry[4..8].copy_from_slice(&(Slot::A.xip_start() + 513).to_le_bytes());
        let proof = sign(&key, candidate, 17, &wrong_entry);
        session.prepare(&proof).unwrap();
        session.admit_prepared(&proof).unwrap();
        drive(&mut session, &begin(&wrong_entry)).unwrap();
        assert_eq!(
            send_data(&mut session, &wrong_entry, 0, PAGE),
            Err(Error::Invalid)
        );
    }
    assert_eq!(flash.mutation_count(), count);
}

#[test]
fn downloaded_identity_or_digest_mismatch_cannot_publish() {
    let key = signer();
    let current = target(Slot::A, Runtime::FreeRtos, Role::DualRole);
    let candidate = target(Slot::B, Runtime::FreeRtos, Role::Peripheral);
    let old = image(current, 16);
    let golden = image(candidate, 17);
    for index in [IDENTITY_OFFSET + 7, 4501] {
        let mut next = golden.clone();
        next[index] ^= 1;
        let pinned = if index < SECTOR { &next } else { &golden };
        let proof = sign(&key, candidate, 17, pinned);
        let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
        {
            let mut session =
                DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
            session.prepare(&proof).unwrap();
            session.admit_prepared(&proof).unwrap();
            drive(&mut session, &begin(pinned)).unwrap();
            send_data(&mut session, &next, 0, next.len()).unwrap();
            assert_eq!(drive(&mut session, &[3]), Err(Error::Invalid));
        }
        assert_eq!(
            select_boot(&mut flash, key.verifying_key()),
            Ok(BootTarget::Confirmed(Slot::A))
        );
        assert!(
            flash
                .erases
                .iter()
                .all(|&address| Slot::B.range().contains(&address))
        );
    }
}

#[test]
fn torn_journal_and_transient_media_reads_leave_a_bootable_confirmed_slot() {
    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::DualRole);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::Peripheral);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    for cut_at in [0, 7, 8] {
        let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
        let before = flash.bytes.clone();
        flash.cut_marker = Some(cut_at);
        {
            let mut session =
                DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
            transfer(&mut session, &next, &proof);
            assert_eq!(drive(&mut session, &[3]), Err(Error::Media));
            if cut_at == 8 {
                session.suspend();
                session.admit_prepared(&proof).unwrap();
                drive(&mut session, &[3]).unwrap();
            }
        }
        if cut_at < 8 {
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Confirmed(Slot::A))
            );
        } else {
            flash.fail_read = Some(Slot::B.range().start);
            let count = flash.mutation_count();
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Err(Error::Media)
            );
            assert_eq!(flash.mutation_count(), count);
            flash.fail_read = None;
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Trial(Slot::B))
            );
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Confirmed(Slot::A))
            );
        }
        assert_retained(&flash, &before, Slot::B);
    }
}

#[test]
fn interrupted_trial_decisions_follow_the_last_durable_commit() {
    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::DualRole);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::Peripheral);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let mut installed = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    {
        let mut session =
            DpSession::open(&mut installed, Slot::A.xip_start(), key.verifying_key()).unwrap();
        transfer(&mut session, &next, &proof);
        drive(&mut session, &[3]).unwrap();
    }
    let pending = installed.bytes;
    for (confirm, written) in [(false, 7), (false, 8), (true, 7), (true, 8)] {
        let mut flash = Nor {
            bytes: pending.clone(),
            writes: 0,
            erases: Vec::new(),
            cut_marker: None,
            fail_read: None,
        };
        if confirm {
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Ok(BootTarget::Trial(Slot::B))
            );
            flash.cut_marker = Some(written);
            assert_eq!(
                confirm_boot(&mut flash, key.verifying_key(), Slot::B.xip_start()),
                Err(Error::Media)
            );
        } else {
            flash.cut_marker = Some(written);
            assert_eq!(
                select_boot(&mut flash, key.verifying_key()),
                Err(Error::Media)
            );
        }
        let expected = match (confirm, written) {
            (false, 7) => BootTarget::Trial(Slot::B),
            (true, 8) => BootTarget::Confirmed(Slot::B),
            _ => BootTarget::Confirmed(Slot::A),
        };
        assert_eq!(select_boot(&mut flash, key.verifying_key()), Ok(expected));
        assert_retained(&flash, &pending, Slot::B);
    }
}

#[test]
fn cold_boot_requires_a_verified_watchdog_and_preserves_fallback() {
    use fr8029dp_bringup::ab_ota::{BootError, WatchdogAction, prepare_boot};

    let key = signer();
    for runtime in [Runtime::BareMetal, Runtime::FreeRtos] {
        for from in [Slot::A, Slot::B] {
            let current = target(from, runtime, Role::Peripheral);
            let candidate = target(from.other(), runtime, Role::DualRole);
            let old = image(current, 16);
            let next = image(candidate, 17);
            let proof = sign(&key, candidate, 17, &next);
            let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
            {
                let mut session =
                    DpSession::open(&mut flash, from.xip_start(), key.verifying_key()).unwrap();
                transfer(&mut session, &next, &proof);
                drive(&mut session, &[3]).unwrap();
            }
            let pending = flash.bytes;
            for (answers, expected) in [
                (&[false][..], Err(BootError::Watchdog)),
                (&[true, true][..], Ok(BootTarget::Trial(from.other()))),
                (&[true, false, true][..], Ok(BootTarget::Confirmed(from))),
                (&[true, false, false][..], Err(BootError::Watchdog)),
            ] {
                let mut flash = Nor {
                    bytes: pending.clone(),
                    writes: 0,
                    erases: Vec::new(),
                    cut_marker: None,
                    fail_read: None,
                };
                let mut actions = Vec::new();
                assert_eq!(
                    prepare_boot(&mut flash, key.verifying_key(), |action| {
                        actions.push(action);
                        answers[actions.len() - 1]
                    }),
                    expected
                );
                let expected_actions = [
                    WatchdogAction::Disarm,
                    WatchdogAction::ArmTrial,
                    WatchdogAction::Disarm,
                ];
                assert_eq!(actions, expected_actions[..answers.len()]);
                if answers.len() == 1 {
                    assert_eq!(flash.mutation_count(), 0);
                } else {
                    assert_eq!(
                        prepare_boot(&mut flash, key.verifying_key(), |action| {
                            assert_eq!(action, WatchdogAction::Disarm);
                            true
                        }),
                        Ok(BootTarget::Confirmed(from))
                    );
                }
                assert_retained(&flash, &pending, from.other());
            }
        }
    }
}

#[test]
fn reboot_rechecks_signatures_and_the_published_payload() {
    let key = signer();
    let current = target(Slot::A, Runtime::BareMetal, Role::Peripheral);
    let candidate = target(Slot::B, Runtime::BareMetal, Role::DualRole);
    let old = image(current, 16);
    let next = image(candidate, 17);
    let proof = sign(&key, candidate, 17, &next);
    let mut flash = Nor::started(&old, current, &sign(&key, current, 16, &old), &key);
    {
        let mut session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        transfer(&mut session, &next, &proof);
        drive(&mut session, &[3]).unwrap();
    }
    let count = flash.mutation_count();
    let untrusted = SigningKey::from_slice(&[8; 32]).unwrap();
    assert_eq!(
        select_boot(&mut flash, untrusted.verifying_key()),
        Err(Error::Invalid)
    );
    assert_eq!(flash.mutation_count(), count);
    flash.bytes[Slot::B.range().start as usize + 5000] ^= 1;
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Confirmed(Slot::A))
    );
}

#[test]
#[ignore = "requires compiled seq 16 and 17 DP slot images in FR29DP_AB_TEST_IMAGES"]
fn actual_role_slot_images_resume_and_confirm_or_roll_back() {
    let path = std::path::PathBuf::from(std::env::var_os("FR29DP_AB_TEST_IMAGES").unwrap());
    let key = signer();
    let public = key.verifying_key().to_sec1_point(false);
    fn artifact(
        path: &std::path::Path,
        public: &[u8],
        slot: Slot,
        runtime: Runtime,
        role: Role,
        release: u32,
    ) -> (Vec<u8>, [u8; 72]) {
        let role_name = if role == Role::Peripheral {
            "peripheral"
        } else {
            "dual"
        };
        let runtime_name = if runtime == Runtime::BareMetal {
            "bare"
        } else {
            "rtos"
        };
        let stem = format!("ble-gatt-{role_name}-{runtime_name}-{slot:?}-{release}");
        let bytes = std::fs::read(path.join(format!("{stem}.bin"))).unwrap();
        assert!(
            bytes.get(APP_RELEASE_KEY_OFFSET..APP_RELEASE_KEY_OFFSET + RELEASE_KEY_BYTES)
                == Some(public),
            "{stem} must include the BLE OTA fixture public key"
        );
        let packed: [u8; 72] = std::fs::read(path.join(format!("{stem}.manifest")))
            .unwrap()
            .try_into()
            .unwrap();
        let expected = ReleaseManifest::new(
            target(slot, runtime, role),
            release,
            manifest(&bytes).unwrap(),
        )
        .unwrap()
        .encode();
        assert_eq!(packed, expected);
        (bytes, packed)
    }
    let mut completed = 0;
    for runtime in [Runtime::BareMetal, Runtime::FreeRtos] {
        for from in [Slot::A, Slot::B] {
            for old_role in [Role::Peripheral, Role::DualRole] {
                let (old, manifest) =
                    artifact(&path, public.as_bytes(), from, runtime, old_role, 16);
                let current = sign_body(&key, manifest);
                for new_role in [Role::Peripheral, Role::DualRole] {
                    let (new, manifest) = artifact(
                        &path,
                        public.as_bytes(),
                        from.other(),
                        runtime,
                        new_role,
                        17,
                    );
                    let candidate = sign_body(&key, manifest);
                    for confirm in [true, false] {
                        cycle(
                            &old,
                            &new,
                            target(from, runtime, old_role),
                            target(from.other(), runtime, new_role),
                            [&current, &candidate],
                            confirm,
                        );
                        completed += 1;
                    }
                }
            }
        }
    }
    assert_eq!(completed, 32);
    println!("{completed} signed DP updates across two slots, two runtimes and two roles");
}

#[cfg(feature = "ab-tools")]
#[test]
fn confirmed_readback_checks_the_durable_release_and_its_full_image_without_writes() {
    use fr8029dp_bringup::ab_ota::inspect_confirmed_release;
    use moteframe_ota::release::MANIFEST_BYTES;

    let key = signer();
    let unrelated = SigningKey::from_slice(&[9; 32]).unwrap();
    let running = target(Slot::A, Runtime::FreeRtos, Role::DualRole);
    let candidate = target(Slot::B, Runtime::FreeRtos, Role::Peripheral);
    let old = image(running, 16);
    let new = image(candidate, 17);
    let before = sign(&key, running, 16, &old);
    let after = sign(&key, candidate, 17, &new);
    let mut flash = Nor::started(&old, running, &before, &key);
    let inspect = |flash: &mut Nor| {
        let operations = flash.mutation_count();
        let result = inspect_confirmed_release(flash, key.verifying_key());
        assert_eq!(flash.mutation_count(), operations);
        result
    };
    assert_eq!(
        inspect(&mut flash).unwrap(),
        (
            Slot::A,
            before.encode()[..MANIFEST_BYTES].try_into().unwrap()
        )
    );
    let operations = flash.mutation_count();
    assert_eq!(
        inspect_confirmed_release(&mut flash, unrelated.verifying_key()),
        Err(Error::Invalid)
    );
    assert_eq!(flash.mutation_count(), operations);

    {
        let mut session =
            DpSession::open(&mut flash, Slot::A.xip_start(), key.verifying_key()).unwrap();
        transfer(&mut session, &new, &after);
        drive(&mut session, &[3]).unwrap();
    }
    assert_eq!(inspect(&mut flash), Err(Error::Pending));
    assert_eq!(
        select_boot(&mut flash, key.verifying_key()),
        Ok(BootTarget::Trial(Slot::B))
    );
    assert_eq!(inspect(&mut flash), Err(Error::Pending));

    let mut rollback = flash.clone();
    assert_eq!(
        select_boot(&mut rollback, key.verifying_key()),
        Ok(BootTarget::Confirmed(Slot::A))
    );
    assert_eq!(
        inspect(&mut rollback).unwrap(),
        (
            Slot::A,
            before.encode()[..MANIFEST_BYTES].try_into().unwrap()
        )
    );

    confirm_boot(&mut flash, key.verifying_key(), Slot::B.xip_start()).unwrap();
    assert_eq!(
        inspect(&mut flash).unwrap(),
        (
            Slot::B,
            after.encode()[..MANIFEST_BYTES].try_into().unwrap()
        )
    );
    flash.bytes[Slot::B.range().start as usize + new.len() - 1] ^= 1;
    assert_eq!(inspect(&mut flash), Err(Error::Invalid));
}
