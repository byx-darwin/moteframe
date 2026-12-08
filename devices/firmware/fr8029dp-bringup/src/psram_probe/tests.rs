use super::{RetentionLayoutError, RetentionProbe, prepare_retention, verify_retention};
use core::cell::Cell;
use fr8029dp_chip::psram::{
    Action, CAPACITY, Controller, Error, Limit, Psram, Retention, USABLE_BYTES, Wake,
};

const LIMIT: Limit = Limit::new(u64::MAX, 1024);

#[derive(Default)]
struct Memory<'a> {
    lost_at_gate: Option<usize>,
    drop_write: Option<usize>,
    gated: bool,
    words: [[u8; 4]; 6],
    read: [u8; 4],
    observed_gate: Option<&'a Cell<bool>>,
    clock_enables: Option<&'a Cell<u32>>,
}

fn word(offset: usize) -> usize {
    match offset {
        0 => 0,
        4 => 1,
        n if n == CAPACITY - 4 => 2,
        8 => 3,
        n if n == CAPACITY - 8 => 4,
        12 => 5,
        _ => panic!("retention probe accessed an unexpected physical address"),
    }
}

impl Controller for Memory<'_> {
    type Error = ();

    fn now(&self) -> u64 {
        0
    }

    fn idle(&mut self) -> Result<bool, ()> {
        assert!(!self.gated, "the probe polled QSPI after gating it");
        Ok(true)
    }

    fn issue(&mut self, action: Action) -> Result<(), ()> {
        match action {
            Action::EnableClock => {
                self.gated = false;
                if let Some(count) = self.clock_enables {
                    count.set(count.get() + 1);
                }
            }
            Action::Reset => self.words.fill([0; 4]),
            Action::GateClock => {
                self.gated = true;
                if let Some(observed) = self.observed_gate {
                    observed.set(true);
                }
                if let Some(index) = self.lost_at_gate {
                    self.words[index][0] ^= 1;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn begin_read(&mut self, offset: usize, len: usize) -> Result<(), ()> {
        assert!(!self.gated);
        assert_eq!(len, 4);
        self.read = self.words[word(offset)];
        Ok(())
    }

    fn read_result(&mut self) -> Result<[u8; 4], ()> {
        assert!(!self.gated);
        Ok(self.read)
    }

    fn write(&mut self, offset: usize, data: &[u8]) -> Result<(), ()> {
        assert!(!self.gated);
        let index = word(offset);
        if self.drop_write != Some(index) {
            self.words[index].copy_from_slice(data);
        }
        Ok(())
    }
}

const ASSET_RANGES: &[core::ops::Range<usize>] = &[0..4, USABLE_BYTES - 4..USABLE_BYTES];
const BOARD_RETENTION: RetentionProbe =
    match RetentionProbe::new([4, USABLE_BYTES - 8], ASSET_RANGES) {
        Ok(probe) => probe,
        Err(_) => panic!("board test ranges must leave space for both check words"),
    };

#[test]
fn rejects_bad_sentinel_or_protected_ranges_before_access() {
    for offsets in [[usize::MAX, 12], [4, USABLE_BYTES], [5, 12]] {
        assert_eq!(
            RetentionProbe::new(offsets, &[]),
            Err(RetentionLayoutError::Address)
        );
    }
    assert_eq!(
        RetentionProbe::new([4, 4], &[]),
        Err(RetentionLayoutError::Duplicate)
    );
    assert_eq!(
        RetentionProbe::new([4, 8], &[core::ops::Range { start: 3, end: 2 }]),
        Err(RetentionLayoutError::ProtectedRange)
    );
    assert_eq!(
        RetentionProbe::new([4, 8], core::slice::from_ref(&(0..USABLE_BYTES + 1))),
        Err(RetentionLayoutError::ProtectedRange)
    );
    for protected in [3..5, 7..8, 11..12] {
        assert_eq!(
            RetentionProbe::new([4, 8], &[protected]),
            Err(RetentionLayoutError::Overlap)
        );
    }
    assert!(RetentionProbe::new([4, 8], &[3..4, 6..6, 12..16]).is_ok());
}

#[test]
fn board_retention_preserves_assets_at_both_usable_ends() -> Result<(), Error<()>> {
    let mut ram = Psram::new(Memory::default());
    ram.cold_start(LIMIT)?;
    for (range, value) in ASSET_RANGES.iter().zip([[1, 2, 3, 4], [5, 6, 7, 8]]) {
        ram.buffer(range.clone())?.write(0, &value, LIMIT)?;
    }

    BOARD_RETENTION.prepare(&mut ram, LIMIT)?;
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    assert_eq!(
        BOARD_RETENTION.wake(&mut ram, Retention::Confirmed, LIMIT)?,
        Wake::Retained
    );
    for (range, expected) in ASSET_RANGES.iter().zip([[1, 2, 3, 4], [5, 6, 7, 8]]) {
        let mut actual = [0; 4];
        ram.buffer(range.clone())?.read(0, &mut actual, LIMIT)?;
        assert_eq!(actual, expected);
    }
    Ok(())
}

#[test]
fn rejects_corruption_in_either_board_word_until_cold_recovery() -> Result<(), Error<()>> {
    for lost_at_gate in [3, 4] {
        let mut ram = Psram::new(Memory {
            lost_at_gate: Some(lost_at_gate),
            ..Memory::default()
        });
        ram.cold_start(LIMIT)?;
        BOARD_RETENTION.prepare(&mut ram, LIMIT)?;
        assert_eq!(
            BOARD_RETENTION.wake(&mut ram, Retention::Confirmed, LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
        ram.cold_start(LIMIT)?;
        assert!(ram.buffer(0..4).is_ok());
    }
    Ok(())
}

#[test]
fn known_power_loss_requires_cold_start_without_enabling_qspi() -> Result<(), Error<()>> {
    let clock_enables = Cell::new(0);
    let mut ram = Psram::new(Memory {
        clock_enables: Some(&clock_enables),
        ..Memory::default()
    });
    ram.cold_start(LIMIT)?;
    BOARD_RETENTION.prepare(&mut ram, LIMIT)?;
    assert_eq!(
        BOARD_RETENTION.wake(&mut ram, Retention::UnknownOrLost, Limit::new(0, 0))?,
        Wake::ContentsLost
    );
    assert_eq!(clock_enables.get(), 1);
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    ram.cold_start(LIMIT)?;
    assert_eq!(clock_enables.get(), 2);
    Ok(())
}

#[test]
fn closes_access_until_warm_recalibration_preserves_both_ends() -> Result<(), Error<()>> {
    let mut psram = Psram::new(Memory::default());
    psram.cold_start(LIMIT)?;

    prepare_retention(&mut psram, LIMIT)?;
    assert!(matches!(psram.buffer(0..4), Err(Error::Unavailable)));
    assert!(matches!(
        psram.buffer(USABLE_BYTES - 4..USABLE_BYTES),
        Err(Error::Unavailable)
    ));

    verify_retention(&mut psram, LIMIT)?;
    assert!(psram.buffer(0..4).is_ok());
    Ok(())
}

#[test]
fn detects_one_bit_lost_at_either_end_during_the_gated_interval() -> Result<(), Error<()>> {
    for lost_at_gate in [1, 2] {
        let mut psram = Psram::new(Memory {
            lost_at_gate: Some(lost_at_gate),
            ..Memory::default()
        });
        psram.cold_start(LIMIT)?;
        prepare_retention(&mut psram, LIMIT)?;
        assert_eq!(
            verify_retention(&mut psram, LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert!(matches!(psram.buffer(0..4), Err(Error::Unavailable)));
        psram.cold_start(LIMIT)?;
        let rebuilt = [0x55; 4];
        psram.buffer(0..4)?.write(0, &rebuilt, LIMIT)?;
        let mut restored = [0; 4];
        psram.buffer(0..4)?.read(0, &mut restored, LIMIT)?;
        assert_eq!(restored, rebuilt);
    }
    Ok(())
}

#[test]
fn checks_that_both_sentinels_were_written_before_gating() -> Result<(), Error<()>> {
    for drop_write in [1, 2] {
        let mut psram = Psram::new(Memory {
            drop_write: Some(drop_write),
            ..Memory::default()
        });
        psram.cold_start(LIMIT)?;
        assert_eq!(
            prepare_retention(&mut psram, LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert!(psram.buffer(0..4).is_ok());
    }
    Ok(())
}

#[test]
fn retention_preparation_debits_one_budget_before_gating() -> Result<(), Error<()>> {
    let gated = Cell::new(false);
    let mut ram = Psram::new(Memory {
        observed_gate: Some(&gated),
        ..Memory::default()
    });
    ram.cold_start(LIMIT)?;
    // Each of the two aligned writes and reads takes two polls in this stopped-clock model.
    assert_eq!(
        prepare_retention(&mut ram, Limit::new(u64::MAX, 8)),
        Err(Error::Timeout)
    );
    assert!(!gated.get());
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    ram.cold_start(LIMIT)?;
    prepare_retention(&mut ram, Limit::new(u64::MAX, 9))?;
    assert!(gated.get());
    Ok(())
}

#[test]
fn warm_recalibration_and_sentinel_reads_share_the_poll_allowance() -> Result<(), Error<()>> {
    let mut ram = Psram::new(Memory::default());
    ram.cold_start(LIMIT)?;
    prepare_retention(&mut ram, LIMIT)?;
    // Calibration uses 38 polls, leaving one word read within 40 polls.
    assert_eq!(
        verify_retention(&mut ram, Limit::new(u64::MAX, 40)),
        Err(Error::Timeout)
    );
    assert!(matches!(ram.buffer(0..4), Err(Error::Unavailable)));
    ram.cold_start(LIMIT)?;
    prepare_retention(&mut ram, LIMIT)?;
    verify_retention(&mut ram, Limit::new(u64::MAX, 42))?;
    assert!(ram.buffer(0..4).is_ok());
    Ok(())
}

#[cfg(feature = "spi-panel-probe")]
#[test]
fn asset_reads_share_the_poll_limit_and_validate_bounds_before_io() -> Result<(), Error<()>> {
    use crate::panel_probe::PsramSource;
    use moteframe_core::ReadAt;

    let payload = [0xf8, 0, 0x07, 0xe0];
    let mut psram = Psram::new(Memory::default());
    psram.cold_start(LIMIT)?;
    psram.buffer(0..4)?.write(0, &payload, LIMIT)?;
    {
        let mut asset = PsramSource::new(&mut psram, 0..4, Limit::new(u64::MAX, 3))?;
        let mut bytes = [0xaa; 4];
        assert_eq!(asset.capacity(), 4);
        assert_eq!(asset.read_exact(1, &mut bytes), Err(Error::OutOfBounds));
        assert_eq!(bytes, [0xaa; 4]);
        assert_eq!(asset.read_exact(4, &mut []), Ok(()));
        assert_eq!(asset.read_exact(5, &mut []), Err(Error::OutOfBounds));

        asset.read_exact(0, &mut bytes)?;
        assert_eq!(bytes, payload);
        bytes.fill(0xaa);
        assert_eq!(asset.read_exact(0, &mut bytes), Err(Error::Timeout));
        assert_eq!(bytes, [0xaa; 4]);
        assert_eq!(asset.read_exact(0, &mut bytes), Err(Error::Unavailable));
    }
    assert!(matches!(psram.buffer(0..4), Err(Error::Unavailable)));
    psram.cold_start(LIMIT)?;
    psram.buffer(0..4)?.write(0, &payload, LIMIT)?;
    let mut asset = PsramSource::new(&mut psram, 0..4, LIMIT)?;
    let mut rebuilt = [0; 4];
    asset.read_exact(0, &mut rebuilt)?;
    assert_eq!(rebuilt, payload);
    Ok(())
}

#[cfg(feature = "psram-display")]
mod managed_assets {
    use super::{LIMIT, Limit, Memory, Retention, RetentionLayoutError, USABLE_BYTES, Wake};
    use crate::panel_probe::{AssetLayout, PsramAssets};
    use fr8029dp_chip::psram::Error;
    use moteframe_core::ReadAt;

    const LAYOUT: AssetLayout = match AssetLayout::new(0..8, [8, USABLE_BYTES - 8]) {
        Ok(layout) => layout,
        Err(_) => panic!("material range must leave space for both check words"),
    };

    #[test]
    fn first_frame_source_requires_a_verified_contiguous_load() {
        assert!(matches!(
            AssetLayout::new(0..8, [4, USABLE_BYTES - 8]),
            Err(RetentionLayoutError::Overlap)
        ));
        let mut assets = PsramAssets::new(Memory::default(), LAYOUT);
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assets.start_reload(LIMIT).unwrap();
        assert_eq!(
            assets.write_next(4, &[9; 4], LIMIT),
            Err(Error::OutOfBounds)
        );
        assert_eq!(assets.write_next(0, &[1; 4], LIMIT), Ok(4));
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assert_eq!(assets.prepare_sleep(LIMIT), Err(Error::Unavailable));
        assert_eq!(
            assets.write_next(4, &[2; 5], LIMIT),
            Err(Error::OutOfBounds)
        );
        assert_eq!(assets.write_next(4, &[2; 4], LIMIT), Ok(8));

        let mut out = [0; 8];
        let mut source = assets.source(LIMIT).unwrap();
        source.read_exact(0, &mut out).unwrap();
        assert_eq!(out, [1, 1, 1, 1, 2, 2, 2, 2]);
    }

    #[test]
    fn retention_decision_controls_whether_the_old_frame_can_be_borrowed() {
        let mut assets = PsramAssets::new(Memory::default(), LAYOUT);
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[7; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assert_eq!(assets.wake(Retention::Confirmed, LIMIT), Ok(Wake::Retained));
        let mut out = [0; 8];
        assets
            .source(LIMIT)
            .unwrap()
            .read_exact(0, &mut out)
            .unwrap();
        assert_eq!(out, [7; 8]);

        assets.prepare_sleep(LIMIT).unwrap();
        assert_eq!(
            assets.wake(Retention::UnknownOrLost, LIMIT),
            Ok(Wake::ContentsLost)
        );
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[3; 4], LIMIT).unwrap();
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assets.write_next(4, &[4; 4], LIMIT).unwrap();
        assets
            .source(LIMIT)
            .unwrap()
            .read_exact(0, &mut out)
            .unwrap();
        assert_eq!(out, [3, 3, 3, 3, 4, 4, 4, 4]);
    }

    #[test]
    fn checked_wake_publishes_the_region_only_after_every_chunk_matches() {
        let mut assets = PsramAssets::new(Memory::default(), LAYOUT);
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[7; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();

        assert_eq!(
            assets.wake_for_verification(Retention::Confirmed, LIMIT),
            Ok(Wake::Retained)
        );
        assert!(!assets.is_ready());
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assert_eq!(
            assets.verify_next(4, &[7; 4], LIMIT),
            Err(Error::OutOfBounds)
        );
        assert_eq!(
            assets.write_next(0, &[9; 4], LIMIT),
            Err(Error::Unavailable)
        );
        assert_eq!(assets.verify_next(0, &[7; 4], LIMIT), Ok(4));
        assert!(!assets.is_ready());
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assert_eq!(assets.verify_next(4, &[7; 4], LIMIT), Ok(8));
        assert!(assets.is_ready());

        let mut output = [0; 8];
        assets
            .source(LIMIT)
            .unwrap()
            .read_exact(0, &mut output)
            .unwrap();
        assert_eq!(output, [7; 8]);
    }

    #[test]
    fn checked_wake_detects_asset_corruption_even_when_both_sentinels_match() {
        let mut assets = PsramAssets::new(
            Memory {
                lost_at_gate: Some(3),
                ..Memory::default()
            },
            LAYOUT,
        );
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[7; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();
        assert_eq!(
            assets.wake_for_verification(Retention::Confirmed, LIMIT),
            Ok(Wake::Retained)
        );
        assert_eq!(assets.verify_next(0, &[7; 4], LIMIT), Ok(4));
        assert_eq!(
            assets.verify_next(4, &[7; 4], LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert_eq!(
            assets.verify_next(4, &[7; 4], LIMIT),
            Err(Error::Unavailable)
        );
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));

        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[9; 8], LIMIT).unwrap();
        let mut output = [0; 8];
        assets
            .source(LIMIT)
            .unwrap()
            .read_exact(0, &mut output)
            .unwrap();
        assert_eq!(output, [9; 8]);
    }

    #[test]
    fn checked_wake_never_exposes_a_timed_out_or_unpowered_region() {
        let mut assets = PsramAssets::new(Memory::default(), LAYOUT);
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[7; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();
        assert_eq!(
            assets.wake_for_verification(Retention::Confirmed, LIMIT),
            Ok(Wake::Retained)
        );
        assert_eq!(
            assets.verify_next(0, &[7; 8], Limit::new(u64::MAX, 2)),
            Err(Error::Timeout)
        );
        assert_eq!(
            assets.verify_next(0, &[7; 8], LIMIT),
            Err(Error::Unavailable)
        );
        assert!(!assets.is_ready());

        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[7; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();
        assert_eq!(
            assets.wake_for_verification(Retention::UnknownOrLost, LIMIT),
            Ok(Wake::ContentsLost)
        );
        assert_eq!(
            assets.verify_next(0, &[7; 8], LIMIT),
            Err(Error::Unavailable)
        );
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
    }

    #[test]
    fn exhausted_write_verification_or_render_budget_revokes_the_region() {
        let mut assets = PsramAssets::new(Memory::default(), LAYOUT);
        assets.start_reload(LIMIT).unwrap();
        // Two polls suffice to enter and complete the word write. Readback
        // shares that allowance and cannot publish the written chunk.
        assert_eq!(
            assets.write_next(0, &[6; 4], Limit::new(u64::MAX, 2)),
            Err(Error::Timeout)
        );
        assert!(!assets.is_ready());
        assert_eq!(
            assets.write_next(0, &[6; 4], LIMIT),
            Err(Error::Unavailable)
        );

        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[6; 8], LIMIT).unwrap();
        assert!(assets.is_ready());
        assert_eq!(
            assets
                .source(Limit::new(u64::MAX, 0))
                .unwrap()
                .read_exact(0, &mut [0; 4]),
            Err(Error::Timeout)
        );
        assert!(!assets.is_ready());
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assert_eq!(assets.prepare_sleep(LIMIT), Err(Error::Unavailable));
    }

    #[test]
    fn readback_failure_revokes_the_asset_and_requires_explicit_restart() {
        let mut assets = PsramAssets::new(
            Memory {
                drop_write: Some(3),
                ..Memory::default()
            },
            LAYOUT,
        );
        assets.start_reload(LIMIT).unwrap();
        assert_eq!(
            assets.write_next(0, &[5; 8], LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert_eq!(
            assets.write_next(4, &[5; 4], LIMIT),
            Err(Error::Unavailable)
        );
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));

        let mut assets = PsramAssets::new(
            Memory {
                lost_at_gate: Some(5),
                ..Memory::default()
            },
            LAYOUT,
        );
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[5; 8], LIMIT).unwrap();
        assets.prepare_sleep(LIMIT).unwrap();
        assert_eq!(
            assets.wake(Retention::Confirmed, LIMIT),
            Err(Error::ProbeMismatch)
        );
        assert!(matches!(assets.source(LIMIT), Err(Error::Unavailable)));
        assets.start_reload(LIMIT).unwrap();
        assets.write_next(0, &[9; 8], LIMIT).unwrap();
        let mut out = [0; 8];
        assets
            .source(LIMIT)
            .unwrap()
            .read_exact(0, &mut out)
            .unwrap();
        assert_eq!(out, [9; 8]);
    }
}
