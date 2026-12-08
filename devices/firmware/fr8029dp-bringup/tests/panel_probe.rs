#![cfg(feature = "spi-panel-probe")]
#![allow(clippy::unwrap_used)]

use fr8029dp_bringup::panel_probe::{BacklitPanel, DrawError, Job, PanelError, SetupError, Step};
use moteframe_core::{DelayMs, Dimensions, Display, DisplayBus, Rect};
use moteframe_display::{DcsDisplay, Error, InitStep, Rgb565, SequenceError, SequenceProgress};
use std::{
    cell::RefCell,
    num::{NonZeroU8, NonZeroU16},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TransferFailed;

struct DisplayModel {
    dimensions: Dimensions,
    pixels: Vec<Rgb565>,
    attempts: usize,
    fail_at: Option<usize>,
}

impl DisplayModel {
    fn new(width: u16, height: u16) -> Self {
        Self {
            dimensions: Dimensions::new(width, height),
            pixels: vec![Rgb565::new(0, 0, 0); usize::from(width) * usize::from(height)],
            attempts: 0,
            fail_at: None,
        }
    }
}

impl Display for DisplayModel {
    type Color = Rgb565;
    type Error = TransferFailed;

    fn dimensions(&self) -> Dimensions {
        self.dimensions
    }

    fn write(&mut self, rectangle: Rect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
        assert!(rectangle.fits(self.dimensions));
        assert_eq!(rectangle.height, 1);
        assert_eq!(pixels.len(), usize::from(rectangle.width));
        assert!(pixels.len() <= 32);
        self.attempts += 1;
        let start = usize::from(rectangle.y) * usize::from(self.dimensions.width)
            + usize::from(rectangle.x);
        if self.fail_at == Some(self.attempts) {
            self.pixels[start] = pixels[0]; // A real failed write can be partial.
            return Err(TransferFailed);
        }
        self.pixels[start..start + pixels.len()].copy_from_slice(pixels);
        Ok(())
    }
}

#[test]
fn full_frame_covers_all_pixels_with_color_bands_and_distinct_corners() {
    let mut display = DisplayModel::new(41, 3);
    {
        let mut job = Job::bars(&mut display).unwrap();
        let mut pixels = [Rgb565::new(0, 0, 0); 64];
        for y in 0..3 {
            assert_eq!(
                job.step(&mut pixels),
                Ok(Step::Written(Rect::new(0, y, 32, 1)))
            );
            assert_eq!(
                job.step(&mut pixels),
                Ok(Step::Written(Rect::new(32, y, 9, 1)))
            );
        }
        assert_eq!(job.step(&mut []), Ok(Step::Complete));
    }
    assert_eq!(display.attempts, 6);
    assert_eq!(display.pixels[0], Rgb565::new(31, 0, 0));
    assert_eq!(display.pixels[40], Rgb565::new(31, 63, 0));
    assert_eq!(display.pixels[82], Rgb565::new(0, 63, 31));
    assert_eq!(display.pixels[122], Rgb565::new(31, 0, 31));
    assert_eq!(display.pixels[41..47], [Rgb565::new(31, 0, 0); 6]);
    assert_eq!(display.pixels[47], Rgb565::new(0, 63, 0));
}

#[test]
fn partial_update_only_writes_the_requested_area_with_the_callers_buffer() {
    let color = Rgb565::new(0, 63, 31);
    let mut display = DisplayModel::new(12, 4);
    {
        let mut job = Job::fill(&mut display, Rect::new(5, 1, 5, 2), color).unwrap();
        assert_eq!(job.step(&mut []), Err(DrawError::EmptyScratch));
        let mut pixels = [Rgb565::new(0, 0, 0); 3];
        for y in 1..3 {
            assert_eq!(
                job.step(&mut pixels),
                Ok(Step::Written(Rect::new(5, y, 3, 1)))
            );
            assert_eq!(
                job.step(&mut pixels),
                Ok(Step::Written(Rect::new(8, y, 2, 1)))
            );
        }
        assert_eq!(job.step(&mut pixels), Ok(Step::Complete));
    }
    assert_eq!(display.attempts, 4);
    for y in 0..4 {
        for x in 0..12 {
            let expected = if (5..10).contains(&x) && (1..3).contains(&y) {
                color
            } else {
                Rgb565::new(0, 0, 0)
            };
            assert_eq!(display.pixels[y * 12 + x], expected);
        }
    }
}

#[test]
fn rejects_invalid_geometry_and_cannot_resume_after_a_partial_write() {
    let mut display = DisplayModel::new(8, 3);
    let black = Rgb565::new(0, 0, 0);
    assert!(matches!(
        Job::fill(&mut display, Rect::new(u16::MAX, 0, 5, 1), black),
        Err(SetupError::Region)
    ));
    assert!(matches!(
        Job::fill(&mut display, Rect::new(0, 0, 0, 1), black),
        Err(SetupError::Region)
    ));
    assert!(matches!(
        Job::bars(&mut DisplayModel::new(7, 3)),
        Err(SetupError::PatternSize)
    ));
    assert_eq!(display.attempts, 0);
    display.fail_at = Some(2);
    {
        let mut job = Job::bars(&mut display).unwrap();
        let mut scratch = [black; 4];
        assert!(matches!(job.step(&mut scratch), Ok(Step::Written(_))));
        assert_eq!(
            job.step(&mut scratch),
            Err(DrawError::Display(TransferFailed))
        );
        assert_eq!(job.step(&mut scratch), Err(DrawError::RecoveryRequired));
    }
    assert_eq!(display.attempts, 2);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Power(u8),
    Command(u8),
    Wait(u16),
    Pixels,
}

#[derive(Default)]
struct PanelModel {
    actions: RefCell<Vec<Action>>,
    pixel_failure: std::cell::Cell<bool>,
    light_failures: std::cell::Cell<u8>,
    recorded_pixels: RefCell<Vec<u16>>,
}

impl DisplayBus for &PanelModel {
    type Error = TransferFailed;

    fn command(&mut self, command: u8, _: &[u8]) -> Result<(), Self::Error> {
        self.actions.borrow_mut().push(Action::Command(command));
        Ok(())
    }

    fn pixels(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.actions.borrow_mut().push(Action::Pixels);
        let (values, remainder) = bytes.as_chunks::<2>();
        assert!(remainder.is_empty());
        self.recorded_pixels
            .borrow_mut()
            .extend(values.iter().copied().map(u16::from_be_bytes));
        if self.pixel_failure.get() {
            return Err(TransferFailed);
        }
        Ok(())
    }
}

impl DelayMs for &PanelModel {
    fn delay_ms(&mut self, milliseconds: u16) {
        self.actions.borrow_mut().push(Action::Wait(milliseconds));
    }
}

impl PanelModel {
    fn backlight(&self, level: u8) -> Result<(), u8> {
        self.actions.borrow_mut().push(Action::Power(level));
        let failures = self.light_failures.get();
        self.light_failures.set(failures.saturating_sub(1));
        if failures == 0 { Ok(()) } else { Err(failures) }
    }

    fn panel(&self) -> BacklitPanel<&Self, impl FnMut(u8) -> Result<(), u8>> {
        self.panel_with_dimensions(Dimensions::new(8, 3))
    }

    fn panel_with_dimensions(
        &self,
        dimensions: Dimensions,
    ) -> BacklitPanel<&Self, impl FnMut(u8) -> Result<(), u8>> {
        BacklitPanel::new(
            DcsDisplay::new(self, dimensions, (0, 0)),
            |level| self.backlight(level),
            NonZeroU8::new(64).unwrap(),
        )
    }

    fn count(&self, action: Action) -> usize {
        self.actions
            .borrow()
            .iter()
            .filter(|&&a| a == action)
            .count()
    }
}

const WAKE: &[InitStep<'_>] = &[InitStep::Command(0x11, &[]), InitStep::DelayMs(2)];
const SLEEP: &[InitStep<'_>] = &[InitStep::Command(0x10, &[]), InitStep::DelayMs(2)];
const BLACK: Rgb565 = Rgb565::new(0, 0, 0);

#[test]
fn a_product_first_frame_uses_only_the_supplied_segments_before_lighting() {
    let model = PanelModel::default();
    let mut panel = BacklitPanel::new_with_product_frame(
        DcsDisplay::new(&model, Dimensions::new(5, 2), (0, 0)),
        |level| model.backlight(level),
        NonZeroU8::new(64).unwrap(),
    );
    let mut pixels = [BLACK; 3];
    for generation in 0..2 {
        let mut wake = panel.into_wake(&[]).unwrap();
        assert_eq!(wake.step(0, || false), Ok(SequenceProgress::Complete));
        panel = wake.into_panel();
        let actions = model.actions.borrow().len();
        assert_eq!(panel.step(&mut pixels), Err(PanelError::FrameRequired));
        assert_eq!(model.actions.borrow().len(), actions);
        for (x, y, width) in [(0, 0, 3), (3, 0, 2), (0, 1, 3), (3, 1, 2)] {
            let expected = Rect::new(x, y, width, 1);
            let outcome = panel.step_with_frame(&mut pixels, |rectangle, buffer| {
                assert_eq!(rectangle, expected);
                assert_eq!(buffer.len(), usize::from(width));
                buffer.fill(Rgb565::new(31, 0, 0));
                Ok::<(), TransferFailed>(())
            });
            assert_eq!(outcome, Ok(Step::Written(expected)));
            assert_eq!(model.count(Action::Power(64)), generation);
        }
        assert_eq!(
            panel.step_with_frame(&mut [], |_, _| -> Result<(), TransferFailed> {
                panic!("completion must not call the renderer")
            }),
            Ok(Step::Complete)
        );
        assert_eq!(model.count(Action::Power(64)), generation + 1);
        let mut sleep = panel.into_sleep(&[]).unwrap();
        assert_eq!(sleep.step(0, || false), Ok(SequenceProgress::Complete));
        panel = sleep.into_panel();
    }
    assert_eq!(*model.recorded_pixels.borrow(), [0xf800; 20]);
}

#[test]
fn a_product_render_failure_discards_partial_scratch_and_leaves_the_panel_dark() {
    let model = PanelModel::default();
    let mut panel = BacklitPanel::new_with_product_frame(
        DcsDisplay::new(&model, Dimensions::new(8, 3), (0, 0)),
        |level| model.backlight(level),
        NonZeroU8::new(64).unwrap(),
    );
    panel.wake(WAKE, &mut &model).unwrap();
    let mut pixels = [BLACK; 8];
    panel
        .step_with_frame(&mut pixels, |_, buffer| {
            buffer.fill(BLACK);
            Ok::<(), TransferFailed>(())
        })
        .unwrap();
    let before = model.actions.borrow().len();
    assert_eq!(
        panel.step_with_frame(&mut pixels, |_, buffer| {
            buffer[0] = Rgb565::new(31, 0, 0);
            Err(TransferFailed)
        }),
        Err(PanelError::Frame(TransferFailed))
    );
    assert_eq!(model.actions.borrow().len(), before);
    assert_eq!(model.count(Action::Pixels), 1);
    assert_eq!(model.count(Action::Power(64)), 0);
    assert_eq!(
        panel.step_with_frame(&mut pixels, |_, _| -> Result<(), TransferFailed> {
            panic!("a faulted panel must not call the renderer")
        }),
        Err(PanelError::RecoveryRequired)
    );
}

#[test]
fn a_product_patch_writes_only_the_requested_rect_in_bounded_row_segments() {
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 3];
    let area = Rect::new(2, 1, 5, 2);
    assert_eq!(panel.queue_product_patch(area), Err(PanelError::State));
    panel.wake(WAKE, &mut &model).unwrap();
    while let Step::Written(_) = panel.step(&mut pixels).unwrap() {}
    let frame = model.recorded_pixels.borrow().clone();
    let calls = model.actions.borrow().len();
    for invalid in [
        Rect::new(7, 1, 2, 1),
        Rect::new(1, 1, 0, 1),
        Rect::new(u16::MAX, 0, 2, 1),
    ] {
        assert_eq!(
            panel.queue_product_patch(invalid),
            Err(PanelError::Geometry(SetupError::Region))
        );
    }
    panel.queue_product_patch(area).unwrap();
    assert_eq!(panel.queue_product_patch(area), Err(PanelError::State));
    assert_eq!(panel.step(&mut pixels), Err(PanelError::FrameRequired));
    assert_eq!(model.actions.borrow().len(), calls);
    for (x, y, width) in [(2, 1, 3), (5, 1, 2), (2, 2, 3), (5, 2, 2)] {
        let segment = Rect::new(x, y, width, 1);
        assert_eq!(
            panel.step_with_frame(&mut pixels, |span, buffer| {
                assert_eq!(span, segment);
                assert_eq!(buffer.len(), usize::from(width));
                buffer.fill(Rgb565::new(0, 0, 31));
                Ok::<(), TransferFailed>(())
            }),
            Ok(Step::Written(segment))
        );
    }
    assert_eq!(panel.step(&mut pixels), Ok(Step::Complete));
    assert_eq!(model.count(Action::Power(0)), 1);
    assert_eq!(model.count(Action::Power(64)), 1);
    assert_eq!(
        &*model.recorded_pixels.borrow(),
        &[frame, vec![0x001f; 10]].concat()
    );
}

#[test]
fn a_product_patch_keeps_the_old_picture_or_blanks_a_partial_update() {
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 2];
    let area = Rect::new(2, 1, 4, 1);
    panel.wake(WAKE, &mut &model).unwrap();
    while let Step::Written(_) = panel.step(&mut pixels).unwrap() {}

    panel.queue_product_patch(area).unwrap();
    let calls = model.actions.borrow().len();
    let bad_source = |_: Rect, buffer: &mut [Rgb565]| {
        buffer[0] = Rgb565::new(31, 0, 0);
        Err(TransferFailed)
    };
    assert_eq!(
        panel.step_with_frame(&mut pixels, bad_source),
        Err(PanelError::Patch {
            error: TransferFailed,
            partially_drawn: false,
            backlight_off: None,
        })
    );
    assert_eq!(model.actions.borrow().len(), calls);

    panel.queue_product_patch(area).unwrap();
    assert_eq!(
        panel.step_with_frame(&mut pixels, |_, buffer| {
            buffer.fill(BLACK);
            Ok::<(), TransferFailed>(())
        }),
        Ok(Step::Written(Rect::new(2, 1, 2, 1)))
    );
    let before = model.actions.borrow().len();
    model.light_failures.set(1);
    assert_eq!(
        panel.step_with_frame(&mut pixels, bad_source),
        Err(PanelError::Patch {
            error: TransferFailed,
            partially_drawn: true,
            backlight_off: Some(1),
        })
    );
    assert_eq!(model.actions.borrow()[before..], [Action::Power(0)]);
    assert_eq!(
        panel.queue_product_patch(area),
        Err(PanelError::RecoveryRequired)
    );
    assert_eq!(
        panel.step_with_frame(&mut pixels, bad_source),
        Err(PanelError::RecoveryRequired)
    );
}

#[test]
fn each_wake_keeps_backlight_off_until_the_entire_first_frame() {
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 8];
    for frame in 1..=2 {
        panel.wake(WAKE, &mut &model).unwrap();
        panel.set_brightness(NonZeroU8::new(96).unwrap()).unwrap();
        assert_eq!(panel.step(&mut []), Err(PanelError::EmptyScratch));
        assert!(matches!(
            panel.fill(Rect::new(0, 0, 2, 1), BLACK),
            Err(PanelError::State)
        ));
        for row in 0..3 {
            assert_eq!(
                panel.step(&mut pixels),
                Ok(Step::Written(Rect::new(0, row, 8, 1)))
            );
            assert_eq!(model.count(Action::Power(96)), frame - 1);
        }
        assert_eq!(panel.step(&mut pixels), Ok(Step::Complete));
        assert_eq!(model.count(Action::Power(96)), frame);
        assert_eq!(model.count(Action::Pixels), frame * 3);
        let before_sleep = model.actions.borrow().len();
        panel.sleep(SLEEP, &mut &model).unwrap();
        assert_eq!(
            model.actions.borrow()[before_sleep..],
            [Action::Power(0), Action::Command(0x10), Action::Wait(2)]
        );
        assert!(matches!(panel.step(&mut pixels), Err(PanelError::State)));
    }
}

#[test]
fn failed_pixel_write_blanks_the_panel_and_preserves_both_errors_if_needed() {
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 8];
    panel.wake(WAKE, &mut &model).unwrap();
    for _ in 0..4 {
        panel.step(&mut pixels).unwrap();
    }
    panel.fill(Rect::new(0, 0, 2, 1), BLACK).unwrap();
    model.pixel_failure.set(true);
    model.light_failures.set(1);
    assert_eq!(
        panel.step(&mut pixels),
        Err(PanelError::Display {
            error: Error::Bus(TransferFailed),
            backlight_off: Some(1),
        })
    );
    assert_eq!(model.actions.borrow().last(), Some(&Action::Power(0)));
    let checkpoint = model.actions.borrow().len();
    assert_eq!(panel.step(&mut pixels), Err(PanelError::RecoveryRequired));
    assert_eq!(
        panel.wake(WAKE, &mut &model),
        Err(PanelError::RecoveryRequired)
    );
    assert_eq!(model.actions.borrow().len(), checkpoint);

    let (display, backlight) = panel.into_parts();
    model.pixel_failure.set(false);
    let mut recovered = BacklitPanel::new(display, backlight, NonZeroU8::new(64).unwrap());
    recovered.wake(WAKE, &mut &model).unwrap();
    for _ in 0..4 {
        recovered.step(&mut pixels).unwrap();
    }
    assert_eq!(model.count(Action::Power(64)), 2);
}

#[test]
fn backlight_enable_failure_attempts_off_and_sleep_requires_successful_off() {
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 8];
    panel.wake(WAKE, &mut &model).unwrap();
    for _ in 0..3 {
        panel.step(&mut pixels).unwrap();
    }
    model.light_failures.set(2);
    let before = model.actions.borrow().len();
    assert_eq!(
        panel.step(&mut pixels),
        Err(PanelError::Backlight {
            error: 2,
            backlight_off: Some(1)
        })
    );
    assert_eq!(
        model.actions.borrow()[before..],
        [Action::Power(64), Action::Power(0)]
    );

    let mut panel = model.panel();
    panel.wake(WAKE, &mut &model).unwrap();
    panel.step(&mut pixels).unwrap();
    model.light_failures.set(1);
    assert_eq!(
        panel.sleep(SLEEP, &mut &model),
        Err(PanelError::Backlight {
            error: 1,
            backlight_off: None
        })
    );
    assert_eq!(model.count(Action::Command(0x10)), 0);
    assert_eq!(panel.step(&mut pixels), Err(PanelError::RecoveryRequired));
}

#[test]
fn stepped_sleep_and_wake_cooperate_with_the_radio_and_keep_light_ordering() {
    use SequenceProgress::{CommandSent, Complete, Deferred, Waiting};
    let model = PanelModel::default();
    let mut panel = model.panel();
    let mut pixels = [BLACK; 8];
    let warmup = [InitStep::Command(0x11, &[]), InitStep::DelayMs(120)];

    for start in [0, 500_000] {
        {
            let mut wake = panel.begin_wake(&warmup).unwrap();
            assert_eq!(model.actions.borrow().last(), Some(&Action::Power(0)));
            assert_eq!(wake.step(start, || false), Ok(Deferred));
            assert_eq!(wake.step(start + 1000, || true), Ok(CommandSent));
            let until_us = start + 122_000;
            assert_eq!(wake.step(start + 2000, || false), Ok(Waiting { until_us }));
            for time in (start + 3000..until_us).step_by(1000) {
                assert_eq!(
                    wake.step(time, || panic!("no bus while settling")),
                    Ok(Waiting { until_us })
                );
            }
            assert_eq!(wake.step(until_us, || false), Ok(Complete));
            assert_eq!(model.actions.borrow().last(), Some(&Action::Command(0x11)));
        }
        for _ in 0..3 {
            panel.step(&mut pixels).unwrap();
            assert_eq!(model.actions.borrow().last(), Some(&Action::Pixels));
        }
        assert_eq!(panel.step(&mut pixels), Ok(Step::Complete));
        assert_eq!(model.actions.borrow().last(), Some(&Action::Power(64)));
        let mut sleep = panel.begin_sleep(SLEEP).unwrap().unwrap();
        assert_eq!(model.actions.borrow().last(), Some(&Action::Power(0)));
        assert_eq!(sleep.step(start + 130_000, || false), Ok(Deferred));
        assert_eq!(sleep.step(start + 131_000, || true), Ok(CommandSent));
        let until_us = start + 134_000;
        assert_eq!(
            sleep.step(start + 132_000, || false),
            Ok(Waiting { until_us })
        );
        assert_eq!(sleep.step(until_us, || false), Ok(Complete));
    }
    assert_eq!(model.count(Action::Power(64)), 2);
    assert_eq!(model.count(Action::Wait(2)), 0);
    assert!(panel.begin_sleep(SLEEP).unwrap().is_none());
}

#[test]
fn interrupted_transition_stays_dark_and_requires_explicit_recovery() {
    for clock_error in [false, true] {
        let model = PanelModel::default();
        let mut panel = model.panel();
        {
            let mut wake = panel.begin_wake(WAKE).unwrap();
            assert_eq!(wake.step(400, || true), Ok(SequenceProgress::CommandSent));
            if clock_error {
                assert_eq!(wake.step(399, || true), Err(SequenceError::Clock));
            }
        }
        assert_eq!(
            panel.step(&mut [BLACK; 8]),
            Err(PanelError::RecoveryRequired)
        );
        assert!(matches!(
            panel.begin_wake(WAKE),
            Err(PanelError::RecoveryRequired)
        ));
        assert_eq!(
            *model.actions.borrow(),
            [Action::Power(0), Action::Command(0x11)]
        );
    }
}

#[test]
fn owned_wake_can_live_in_a_board_callback_across_service_passes() {
    use SequenceProgress::{CommandSent, Complete, Deferred, Waiting};

    let model = PanelModel::default();
    let warmup = [InitStep::Command(0x11, &[]), InitStep::DelayMs(120)];
    let mut transition = Some(model.panel().into_wake(&warmup).ok().unwrap());
    let mut panel = None;
    let mut poll_board = |now, admitted| {
        let active = transition.as_mut().unwrap();
        let progress = active.step(now, || admitted).unwrap();
        if progress == Complete {
            panel = transition.take().map(|active| active.into_panel());
        }
        progress
    };
    assert_eq!(poll_board(1_000, false), Deferred);
    assert_eq!(model.count(Action::Command(0x11)), 0);
    assert_eq!(poll_board(2_000, true), CommandSent);
    assert_eq!(poll_board(3_000, true), Waiting { until_us: 123_000 });
    assert_eq!(poll_board(122_999, false), Waiting { until_us: 123_000 });
    assert_eq!(poll_board(123_000, false), Complete);

    let mut panel = panel.unwrap();
    let mut pixels = [BLACK; 8];
    while matches!(panel.step(&mut pixels), Ok(Step::Written(_))) {
        assert_eq!(model.count(Action::Power(64)), 0);
    }
    assert_eq!(model.count(Action::Power(64)), 1);
    let mut sleep = panel.into_sleep(SLEEP).ok().unwrap();
    assert_eq!(model.actions.borrow().last(), Some(&Action::Power(0)));
    assert_eq!(sleep.step(125_000, || true), Ok(CommandSent));
    assert_eq!(
        sleep.step(126_000, || true),
        Ok(Waiting { until_us: 128_000 })
    );
    assert_eq!(sleep.step(128_000, || false), Ok(Complete));

    let mut interrupted = sleep.into_panel().into_wake(WAKE).ok().unwrap();
    assert_eq!(interrupted.step(129_000, || true), Ok(CommandSent));
    let mut faulted = interrupted.into_panel();
    assert_eq!(faulted.step(&mut pixels), Err(PanelError::RecoveryRequired));
    assert_eq!(model.count(Action::Power(64)), 1);
}

#[test]
fn failed_owned_wake_returns_dark_panel_for_recovery() {
    let model = PanelModel::default();
    model.light_failures.set(1);
    let Err((mut panel, error)) = model.panel().into_wake(WAKE) else {
        panic!("turning off the backlight should fail");
    };
    assert_eq!(
        error,
        PanelError::Backlight {
            error: 1,
            backlight_off: None
        }
    );
    assert_eq!(
        panel.step(&mut [BLACK; 8]),
        Err(PanelError::RecoveryRequired)
    );
    assert_eq!(*model.actions.borrow(), [Action::Power(0)]);
    let (_display, _backlight) = panel.into_parts();
}

#[test]
fn scaled_digit_clears_the_old_glyph_in_bounded_row_segments() {
    let model = PanelModel::default();
    let mut panel = model.panel_with_dimensions(Dimensions::new(16, 12));
    let scale = NonZeroU16::new(2).unwrap();
    let mut scratch = [BLACK; 4];
    assert_eq!(panel.show_digit((4, 2), 0, scale), Err(PanelError::State));

    panel.wake(WAKE, &mut &model).unwrap();
    while panel.step(&mut scratch).unwrap() != Step::Complete {}
    let start_actions = model.actions.borrow().len();
    assert_eq!(
        panel.show_digit((4, 2), 10, scale),
        Err(PanelError::Geometry(SetupError::Digit))
    );
    for (origin, size) in [
        ((11, 1), scale),
        ((0, u16::MAX), scale),
        ((0, 0), NonZeroU16::MAX),
    ] {
        assert_eq!(
            panel.show_digit(origin, 1, size),
            Err(PanelError::Geometry(SetupError::Region))
        );
    }
    assert_eq!(model.actions.borrow().len(), start_actions);

    let white = 0xffff;
    for (digit, rows) in [(0, [7_u8, 5, 5, 5, 7]), (1, [2, 6, 2, 2, 7])] {
        model.recorded_pixels.borrow_mut().clear();
        panel.show_digit((4, 2), digit, scale).unwrap();
        assert_eq!(panel.show_digit((4, 2), 2, scale), Err(PanelError::State));
        for y in 2..12 {
            for (x, width) in [(4, 4), (8, 2)] {
                assert_eq!(
                    panel.step(&mut scratch),
                    Ok(Step::Written(Rect::new(x, y, width, 1)))
                );
            }
        }
        assert_eq!(panel.step(&mut scratch), Ok(Step::Complete));
        let expected: Vec<_> = (0..10)
            .flat_map(|y| {
                let row = rows[y / 2];
                (0..6).map(move |x| if row & (4 >> (x / 2)) == 0 { 0 } else { white })
            })
            .collect();
        assert_eq!(*model.recorded_pixels.borrow(), expected);
    }
    assert_eq!(model.count(Action::Power(64)), 1);
}

#[test]
fn idle_panel_defers_bus_work_and_latches_touch_during_sleep() {
    use fr8029dp_bringup::panel_probe::{IdlePanel, IdleStep, PanelWork};
    use std::{convert::Infallible, num::NonZeroU64};

    let model = PanelModel::default();
    let mut display = IdlePanel::new(model.panel(), WAKE, SLEEP, NonZeroU64::new(100).unwrap());
    let mut scratch = [BLACK; 8];
    let mut poll = |now, touch, budget| {
        display.step(
            now,
            touch,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |work| budget == Some(work),
        )
    };
    assert_eq!(poll(0, false, None), Ok(IdleStep::Deferred));
    assert!(model.actions.borrow().is_empty());
    assert_eq!(
        poll(1, false, Some(PanelWork::Backlight)),
        Ok(IdleStep::TransitionStarted)
    );
    assert_eq!(
        poll(2, false, None),
        Ok(IdleStep::Transition(SequenceProgress::Deferred))
    );
    assert_eq!(
        poll(3, false, Some(PanelWork::Command)),
        Ok(IdleStep::Transition(SequenceProgress::CommandSent))
    );
    assert_eq!(
        poll(4, false, None),
        Ok(IdleStep::Transition(SequenceProgress::Waiting {
            until_us: 2_004
        }))
    );
    assert_eq!(
        poll(2_004, false, None),
        Ok(IdleStep::Transition(SequenceProgress::Complete))
    );
    for y in 0..3 {
        assert_eq!(
            poll(2_100 + u64::from(y), false, Some(PanelWork::Draw)),
            Ok(IdleStep::Draw(Step::Written(Rect::new(0, y, 8, 1))))
        );
        assert_eq!(model.count(Action::Power(64)), 0);
    }
    assert_eq!(
        poll(2_103, false, Some(PanelWork::Draw)),
        Ok(IdleStep::Draw(Step::Complete))
    );
    assert_eq!(
        poll(2_203, true, Some(PanelWork::Backlight)),
        Ok(IdleStep::Visible)
    );
    assert_eq!(
        model.count(Action::Power(0)),
        1,
        "the touch at the deadline renews it"
    );
    assert_eq!(poll(2_303, false, None), Ok(IdleStep::Deferred));
    assert_eq!(model.count(Action::Power(0)), 1);
    assert_eq!(
        poll(2_304, false, Some(PanelWork::Backlight)),
        Ok(IdleStep::TransitionStarted)
    );
    assert_eq!(model.actions.borrow().last(), Some(&Action::Power(0)));
    assert_eq!(
        poll(2_305, true, Some(PanelWork::Command)),
        Ok(IdleStep::Transition(SequenceProgress::CommandSent))
    );
    assert_eq!(
        poll(2_306, false, None),
        Ok(IdleStep::Transition(SequenceProgress::Waiting {
            until_us: 4_306
        }))
    );
    assert_eq!(
        poll(4_305, false, Some(PanelWork::Command)),
        Ok(IdleStep::Transition(SequenceProgress::Waiting {
            until_us: 4_306
        }))
    );
    assert_eq!(model.count(Action::Command(0x11)), 1);
    assert_eq!(
        poll(4_306, false, None),
        Ok(IdleStep::Transition(SequenceProgress::Complete))
    );
    assert_eq!(poll(4_307, false, None), Ok(IdleStep::Deferred));
    assert_eq!(
        poll(4_308, false, Some(PanelWork::Backlight)),
        Ok(IdleStep::TransitionStarted)
    );
    assert_eq!(
        poll(4_309, false, Some(PanelWork::Command)),
        Ok(IdleStep::Transition(SequenceProgress::CommandSent))
    );
    assert_eq!(model.count(Action::Command(0x11)), 2);
    assert_eq!(
        model.count(Action::Power(64)),
        1,
        "the second first frame is pending"
    );
}

#[test]
fn idle_panel_stays_dark_after_a_first_frame_fault_and_reclaims_resources() {
    use fr8029dp_bringup::panel_probe::{IdleError, IdlePanel, IdleStep};
    use std::{convert::Infallible, num::NonZeroU64};

    let model = PanelModel::default();
    let mut display = IdlePanel::new(model.panel(), &[], &[], NonZeroU64::new(100).unwrap());
    let mut scratch = [BLACK; 8];
    let mut poll = |now| {
        display.step(
            now,
            false,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |_| true,
        )
    };
    assert_eq!(poll(0), Ok(IdleStep::TransitionStarted));
    assert_eq!(
        poll(1),
        Ok(IdleStep::Transition(SequenceProgress::Complete))
    );
    model.pixel_failure.set(true);
    assert!(matches!(
        poll(2),
        Err(IdleError::Draw(PanelError::Display { .. }))
    ));
    assert_eq!(poll(1), Err(IdleError::Clock));
    let last = model.actions.borrow().len();
    assert_eq!(poll(3), Err(IdleError::Draw(PanelError::RecoveryRequired)));
    assert_eq!(model.actions.borrow().len(), last);
    assert_eq!(model.count(Action::Power(64)), 0);
    let recovered = display.into_panel().unwrap();
    let _ = recovered.into_parts();
}

#[test]
fn idle_panel_distinguishes_lit_refresh_and_settled_sleep_for_power_capture() {
    use fr8029dp_bringup::panel_probe::{IdlePanel, PanelPowerState};
    use std::{convert::Infallible, num::NonZeroU64};

    let model = PanelModel::default();
    let mut panel = IdlePanel::new(model.panel(), &[], SLEEP, NonZeroU64::new(100).unwrap());
    let mut scratch = [BLACK; 8];
    let mut tick = |display: &mut IdlePanel<'_, _, _>, now, touch| {
        display.step(
            now,
            touch,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |_| true,
        )
    };
    assert_eq!(panel.power_state(), PanelPowerState::Unsettled);
    for time in 0..6 {
        tick(&mut panel, time, false).unwrap();
    }
    assert_eq!(panel.power_state(), PanelPowerState::LitIdle);
    panel
        .visible_panel_mut()
        .unwrap()
        .fill(Rect::new(0, 0, 2, 1), BLACK)
        .unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::LitRefresh);
    tick(&mut panel, 6, false).unwrap();
    tick(&mut panel, 7, false).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::LitIdle);

    tick(&mut panel, 105, false).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::Unsettled);
    tick(&mut panel, 106, false).unwrap();
    tick(&mut panel, 107, false).unwrap();
    tick(&mut panel, 2_106, false).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::Unsettled);
    tick(&mut panel, 2_107, false).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::Asleep);

    tick(&mut panel, 2_108, true).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::Unsettled);
    assert_eq!(model.count(Action::Power(64)), 1);
}

#[test]
fn idle_panel_waits_after_the_last_pixel_on_cold_start_and_wake() {
    use fr8029dp_bringup::panel_probe::{IdleError, IdlePanel, IdleStep, PanelWork};
    use std::{
        convert::Infallible,
        num::{NonZeroU32, NonZeroU64},
    };

    let model = PanelModel::default();
    let mut panel = IdlePanel::new(model.panel(), &[], &[], NonZeroU64::new(100).unwrap())
        .with_first_frame_settle(NonZeroU32::new(20).unwrap());
    let mut scratch = [BLACK; 8];
    let requests = RefCell::new(Vec::new());
    let mut step = |now, touch, available| {
        requests.borrow_mut().clear();
        panel.step(
            now,
            touch,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |work| {
                requests.borrow_mut().push(work);
                Some(work) == available
            },
        )
    };

    for start in [0, 185] {
        assert_eq!(
            step(start, true, Some(PanelWork::Backlight)),
            Ok(IdleStep::TransitionStarted)
        );
        assert_eq!(
            step(start + 1, false, None),
            Ok(IdleStep::Transition(SequenceProgress::Complete))
        );
        for y in 0..3 {
            assert_eq!(
                step(start + 2 + u64::from(y), false, Some(PanelWork::Draw)),
                Ok(IdleStep::Draw(Step::Written(Rect::new(0, y, 8, 1))))
            );
        }
        let until_us = start + 70;
        let waiting = Ok(IdleStep::Transition(SequenceProgress::Waiting { until_us }));
        let lights_before = usize::from(start != 0);
        assert_eq!(step(start + 50, false, None), waiting);
        assert_eq!(
            step(start + 49, true, Some(PanelWork::Backlight)),
            Err(IdleError::Clock)
        );
        assert_eq!(
            step(until_us - 1, true, Some(PanelWork::Backlight)),
            waiting
        );
        assert!(requests.borrow().is_empty());
        assert_eq!(model.count(Action::Power(64)), lights_before);
        assert_eq!(
            step(until_us, false, Some(PanelWork::Draw)),
            Ok(IdleStep::Deferred)
        );
        assert_eq!(requests.borrow().as_slice(), &[PanelWork::Backlight]);
        assert_eq!(model.count(Action::Power(64)), lights_before);
        assert_eq!(
            step(start + 83, false, Some(PanelWork::Backlight)),
            Ok(IdleStep::Draw(Step::Complete))
        );
        assert_eq!(model.count(Action::Power(64)), lights_before + 1);
        assert_eq!(model.count(Action::Pixels), (lights_before + 1) * 3);
        assert_eq!(step(start + 182, false, None), Ok(IdleStep::Visible));
        assert_eq!(
            step(start + 183, false, Some(PanelWork::Backlight)),
            Ok(IdleStep::TransitionStarted)
        );
        assert_eq!(
            step(start + 184, false, None),
            Ok(IdleStep::Transition(SequenceProgress::Complete))
        );
    }
}

#[test]
fn idle_panel_rejects_an_unrepresentable_settle_deadline_without_lighting() {
    use fr8029dp_bringup::panel_probe::{IdleError, IdlePanel};
    use std::{
        convert::Infallible,
        num::{NonZeroU32, NonZeroU64},
    };

    let model = PanelModel::default();
    let mut panel = IdlePanel::new(model.panel(), &[], &[], NonZeroU64::MIN)
        .with_first_frame_settle(NonZeroU32::new(20).unwrap());
    let mut scratch = [BLACK; 8];
    for now in 0..5 {
        panel
            .step(
                now,
                false,
                &mut scratch,
                |_, _| Ok::<_, Infallible>(()),
                |_| true,
            )
            .unwrap();
    }
    assert_eq!(model.count(Action::Pixels), 3);
    assert_eq!(
        panel.step(
            u64::MAX - 10,
            false,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |_| panic!("an overflowing deadline must not request I/O")
        ),
        Err(IdleError::Clock)
    );
    assert_eq!(model.count(Action::Power(64)), 0);
}

#[test]
fn idle_panel_coalesces_updates_while_a_patch_or_ble_has_the_window() {
    use fr8029dp_bringup::panel_probe::{IdlePanel, IdleStep, PanelPowerState, PanelWork};
    use std::{convert::Infallible, num::NonZeroU64};

    let model = PanelModel::default();
    let mut panel = IdlePanel::new(model.panel(), &[], &[], NonZeroU64::MAX);
    let mut scratch = [BLACK; 2];
    let mut tick = |panel: &mut IdlePanel<'_, _, _>, now, admitted, value| {
        panel.step(
            now,
            false,
            &mut scratch,
            |_, pixels| {
                pixels.fill(value);
                Ok::<_, Infallible>(())
            },
            |work| admitted || work != PanelWork::Draw,
        )
    };
    for now in 0..15 {
        tick(&mut panel, now, true, BLACK).unwrap();
    }
    model.recorded_pixels.borrow_mut().clear();
    let first = Rect::new(1, 0, 4, 1);
    let old_value = Rgb565::new(31, 0, 0);
    let new_value = Rgb565::new(0, 63, 0);
    panel.invalidate(first).unwrap();
    assert_eq!(panel.power_state(), PanelPowerState::LitRefresh);
    assert_eq!(
        tick(&mut panel, 15, true, old_value),
        Ok(IdleStep::Draw(Step::Written(Rect::new(1, 0, 2, 1))))
    );

    panel.invalidate(Rect::new(1, 0, 2, 1)).unwrap();
    panel.invalidate(Rect::new(5, 0, 2, 1)).unwrap();
    assert_eq!(
        panel.invalidate(Rect::new(8, 0, 1, 1)),
        Err(SetupError::Region)
    );
    let operations = model.actions.borrow().len();
    for now in 16..19 {
        assert_eq!(tick(&mut panel, now, false, BLACK), Ok(IdleStep::Deferred));
    }
    assert_eq!(model.actions.borrow().len(), operations);
    assert_eq!(
        tick(&mut panel, 19, true, old_value),
        Ok(IdleStep::Draw(Step::Written(Rect::new(3, 0, 2, 1))))
    );
    assert_eq!(
        tick(&mut panel, 20, true, BLACK),
        Ok(IdleStep::Draw(Step::Complete))
    );
    assert_eq!(panel.power_state(), PanelPowerState::LitRefresh);
    for (now, x) in [(21, 1), (22, 3), (23, 5)] {
        assert_eq!(
            tick(&mut panel, now, true, new_value),
            Ok(IdleStep::Draw(Step::Written(Rect::new(x, 0, 2, 1))))
        );
    }
    assert_eq!(
        tick(&mut panel, 24, true, BLACK),
        Ok(IdleStep::Draw(Step::Complete))
    );
    assert_eq!(tick(&mut panel, 25, true, BLACK), Ok(IdleStep::Visible));
    assert_eq!(panel.power_state(), PanelPowerState::LitIdle);
    let bytes = model.recorded_pixels.borrow();
    assert_eq!(&bytes[..4], &[0xf800; 4]);
    assert_eq!(&bytes[4..], &[0x07e0; 6]);
}

#[test]
fn idle_panel_repaints_regions_changed_after_a_product_first_frame_starts() {
    use fr8029dp_bringup::panel_probe::{IdlePanel, IdleStep};
    use std::{convert::Infallible, num::NonZeroU64};

    let model = PanelModel::default();
    let hardware = BacklitPanel::new_with_product_frame(
        DcsDisplay::new(&model, Dimensions::new(4, 2), (0, 0)),
        |level| model.backlight(level),
        NonZeroU8::new(64).unwrap(),
    );
    let mut panel = IdlePanel::new(hardware, &[], &[], NonZeroU64::new(30).unwrap());
    let mut scratch = [BLACK; 4];
    let mut tick = |panel: &mut IdlePanel<'_, _, _>, now, touched| {
        panel.step(
            now,
            touched,
            &mut scratch,
            |_, _| Ok::<_, Infallible>(()),
            |_| true,
        )
    };
    panel.invalidate(Rect::new(3, 1, 1, 1)).unwrap();
    tick(&mut panel, 0, false).unwrap();
    tick(&mut panel, 1, false).unwrap();
    assert_eq!(
        tick(&mut panel, 2, false),
        Ok(IdleStep::Draw(Step::Written(Rect::new(0, 0, 4, 1))))
    );
    panel.invalidate(Rect::new(0, 0, 1, 1)).unwrap();
    tick(&mut panel, 3, false).unwrap();
    tick(&mut panel, 4, false).unwrap();
    assert_eq!(
        tick(&mut panel, 5, false),
        Ok(IdleStep::Draw(Step::Written(Rect::new(0, 0, 1, 1))))
    );
    tick(&mut panel, 6, false).unwrap();
    assert_eq!(tick(&mut panel, 7, false), Ok(IdleStep::Visible));

    panel.invalidate(Rect::new(1, 0, 2, 1)).unwrap();
    assert_eq!(tick(&mut panel, 34, false), Ok(IdleStep::TransitionStarted));
    tick(&mut panel, 35, false).unwrap();
    assert_eq!(tick(&mut panel, 36, false), Ok(IdleStep::Asleep));
    panel.invalidate(Rect::new(2, 1, 1, 1)).unwrap();
    tick(&mut panel, 37, true).unwrap();
    tick(&mut panel, 38, false).unwrap();
    for now in 39..42 {
        tick(&mut panel, now, false).unwrap();
    }
    assert_eq!(tick(&mut panel, 42, false), Ok(IdleStep::Visible));
}

#[test]
fn idle_panel_retries_a_queued_patch_after_a_failed_first_segment() {
    use fr8029dp_bringup::panel_probe::{IdleError, IdlePanel, IdleStep, PanelPowerState};
    use std::num::NonZeroU64;

    let model = PanelModel::default();
    let mut panel = IdlePanel::new(model.panel(), &[], &[], NonZeroU64::MAX);
    let mut scratch = [BLACK; 8];
    for now in 0..6 {
        panel
            .step(now, false, &mut scratch, |_, _| Ok::<_, u8>(()), |_| true)
            .unwrap();
    }
    let patch = Rect::new(1, 1, 2, 1);
    panel.invalidate(patch).unwrap();
    let attempts = model.actions.borrow().len();
    assert_eq!(
        panel.step(6, false, &mut [], |_, _| Ok::<_, u8>(()), |_| true),
        Err(IdleError::Draw(PanelError::EmptyScratch))
    );
    assert_eq!(
        panel.step(7, false, &mut scratch, |_, _| Err(42), |_| true),
        Err(IdleError::Draw(PanelError::Patch {
            error: 42,
            partially_drawn: false,
            backlight_off: None,
        }))
    );
    assert_eq!(model.actions.borrow().len(), attempts);
    assert_eq!(panel.power_state(), PanelPowerState::LitRefresh);
    assert_eq!(
        panel.step(
            8,
            false,
            &mut scratch,
            |_, px| {
                px.fill(BLACK);
                Ok::<_, u8>(())
            },
            |_| true
        ),
        Ok(IdleStep::Draw(Step::Written(patch)))
    );
}
