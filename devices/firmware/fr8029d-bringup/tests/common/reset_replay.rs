//! One interruption per fresh NOR. Only the persisted prefix survives a reset.
use super::{
    BootAction, Error, Nor, Receiver, Slot, append, descriptor, frame, image, load, manifest, send,
};
use fr8029d_bringup::{
    boot_journal,
    boot_policy::{BOOT_STATE_A, BOOT_STATE_B},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Publish,
    Attempt,
    Confirm,
}

fn next(seed: &mut u32, limit: usize) -> usize {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*seed >> 8) as usize % limit
}

fn check_boot(nor: &mut Nor, target: Slot, old: &[u8], candidate: &[u8], generation: u32) {
    let record = load(&mut &mut *nor).unwrap().unwrap();
    assert_eq!(record.generation, generation);
    let running = if target == Slot::A { Slot::B } else { Slot::A };
    let prior = descriptor(running, old);
    let new = descriptor(target, candidate);
    assert_eq!(
        record.state.confirmed(),
        if generation == 4 { new } else { prior }
    );
    assert_eq!(record.state.confirm(target).is_ok(), generation == 3);
    let selected = match record.state.boot_action() {
        BootAction::PersistAttempt {
            trial, fallback, ..
        } => {
            assert_eq!(generation, 2);
            assert_eq!((trial, fallback), (new, prior));
            trial
        }
        BootAction::BootConfirmed(image) => {
            assert_ne!(generation, 2);
            assert_eq!(image, if generation == 4 { new } else { prior });
            image
        }
    };
    let start = selected.slot().physical_range().start as usize;
    selected
        .verify(&nor.bytes[start..start + selected.length() as usize])
        .unwrap();
}

fn interrupt_journal(
    nor: &mut Nor,
    running: Slot,
    target: Slot,
    candidate: &[u8],
    stage: Stage,
    cut: (usize, usize),
) -> u32 {
    let trusted = manifest(candidate).unwrap();
    if stage == Stage::Publish {
        nor.journal_cut = Some(cut);
    }
    {
        let mut rx = Receiver::new_ab(&mut *nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, candidate).unwrap();
        let result = rx.receive(&[3]);
        if stage == Stage::Publish {
            assert_eq!(result, Err(Error::Media));
            return 1;
        }
        result.unwrap();
    }
    let published = load(&mut &mut *nor).unwrap().unwrap();
    let BootAction::PersistAttempt { state, .. } = published.state.boot_action() else {
        panic!("FINISH did not publish the trial");
    };
    let (previous, next_state) = if stage == Stage::Attempt {
        (published, state)
    } else {
        let attempted = append(&mut &mut *nor, Some(published), state).unwrap();
        (attempted, attempted.state.confirm(target).unwrap())
    };
    nor.journal_cut = Some(cut);
    assert_eq!(
        append(&mut &mut *nor, Some(previous), next_state),
        Err(boot_journal::Error::Medium(Error::Media))
    );
    if stage == Stage::Attempt { 2 } else { 3 }
}

fn download_reset(nor: &mut Nor, running: Slot, target: Slot, candidate: &[u8], offset: usize) {
    let start = target.physical_range().start as usize;
    let mut expected = nor.bytes.clone();
    let programmed = offset / 256 * 256;
    let sectors = programmed.div_ceil(4096);
    expected[start..start + sectors * 4096].fill(0xff);
    expected[start..start + programmed].copy_from_slice(&candidate[..programmed]);
    let counts = (nor.erases.len(), nor.writes);
    let trusted = manifest(candidate).unwrap();
    {
        let mut rx = Receiver::new_ab(&mut *nor, running, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &candidate[..offset]).unwrap();
    }
    assert_eq!(nor.erases.len() - counts.0, sectors);
    assert_eq!(nor.writes - counts.1, programmed / 256);
    assert!(
        nor.bytes == expected,
        "unexpected persisted pages or touched neighbors"
    );
}

fn restart(nor: &mut Nor, running: Slot, candidate: &[u8], offset: usize) {
    let trusted = manifest(candidate).unwrap();
    let counts = (nor.erases.len(), nor.writes);
    let mut fresh = Receiver::new_ab(&mut *nor, running, trusted);
    for checkpoint in (1..=offset / 4096).rev() {
        let resume = frame(4, &trusted, Some(checkpoint * 4096));
        assert_eq!(fresh.receive(&resume), Err(Error::Invalid));
    }
    // Retry on this very receiver. The only mutations must belong to the
    // clean download and the single journal commit (one erase, two writes).
    fresh.receive(&frame(1, &trusted, None)).unwrap();
    send(&mut fresh, 0, candidate).unwrap();
    fresh.receive(&[3]).unwrap();
    assert_eq!(
        nor.erases.len() - counts.0,
        candidate.len().div_ceil(4096) + 1
    );
    assert_eq!(nor.writes - counts.1, candidate.len().div_ceil(256) + 2);
}

fn unchanged(nor: &Nor, target: Slot, mut before: Vec<u8>) {
    for region in [target.physical_range(), BOOT_STATE_A, BOOT_STATE_B] {
        let span = region.start as usize..region.end as usize;
        before[span.clone()].copy_from_slice(&nor.bytes[span]);
    }
    assert!(
        before == nor.bytes,
        "changed bytes outside inactive slot and journal"
    );
}

#[test]
fn seeded_resets_reopen_the_last_durable_generation() {
    let mut seed = match std::env::var_os("MF_RESET_SEED") {
        None => 0x8029_d001,
        Some(value) => value.to_str().unwrap().parse::<u32>().unwrap(),
    };
    eprintln!("MF_RESET_SEED={seed}");
    for (running, target) in [(Slot::A, Slot::B), (Slot::B, Slot::A)] {
        let old = image(running, 0xc1, 5120);
        let candidate = image(target, 0x37, 8192 + next(&mut seed, 2048));
        let mut nor = Nor::new(running, target, &old);
        let before = nor.bytes.clone();
        let offset = 4096 + next(&mut seed, candidate.len() - 4096);
        eprintln!("{running:?} -> {target:?} download offset={offset}");
        download_reset(&mut nor, running, target, &candidate, offset);
        check_boot(&mut nor, target, &old, &candidate, 1);
        restart(&mut nor, running, &candidate, offset);
        check_boot(&mut nor, target, &old, &candidate, 2);
        unchanged(&nor, target, before);

        for stage in [Stage::Publish, Stage::Attempt, Stage::Confirm] {
            // Include a fully durable marker whose completion callback was lost.
            for cut in [
                (0, next(&mut seed, 4096)),
                (1, next(&mut seed, 88)),
                (2, next(&mut seed, 8)),
                (2, 8),
            ] {
                let mut nor = Nor::new(running, target, &old);
                let before = nor.bytes.clone();
                eprintln!(
                    "{running:?} -> {target:?} {stage:?} operation={} persisted={}",
                    cut.0, cut.1
                );
                let base = interrupt_journal(&mut nor, running, target, &candidate, stage, cut);
                assert!(
                    nor.interrupted && nor.journal_cut.is_none(),
                    "injection missed"
                );
                nor.interrupted = false; // reboot with the persisted prefix
                let expected = base + u32::from(cut == (2, 8));
                check_boot(&mut nor, target, &old, &candidate, expected);
                unchanged(&nor, target, before);
            }
        }
    }
}
