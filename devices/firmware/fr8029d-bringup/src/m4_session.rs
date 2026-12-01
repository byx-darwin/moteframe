//! Foreground response routing for the DEV0.2 touch and acquisition trial.

use crate::{capture_demo::DemoCapture, gatt_runner::GattApplication, touch_panel::PanelPosition};
use core::{cell::Cell, fmt};

/// Most recent touch and buzzer state, published by the board foreground.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PanelReport {
    /// Whether the scan controller initialized successfully.
    pub ready: bool,
    /// Bit 0 represents TK2 and bit 1 represents TK6.
    pub keys: u8,
    /// Slider and wheel readings, with no position when released.
    pub position: PanelPosition,
    /// Whether the PWM output is currently enabled.
    pub buzzer: bool,
    /// Count of transitions from muted to active PWM output.
    pub pulses: u32,
}

/// Shares app state with the single board foreground polling the BLE runner.
pub struct M4Session<'a> {
    capture: &'a DemoCapture,
    panel: &'a Cell<PanelReport>,
    now_us: fn() -> u64,
}

impl fmt::Debug for M4Session<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("M4Session").finish_non_exhaustive()
    }
}

impl<'a> M4Session<'a> {
    /// Routes panel and capture requests using the same monotonic clock as the foreground.
    #[must_use]
    pub const fn new(
        capture: &'a DemoCapture,
        panel: &'a Cell<PanelReport>,
        now_us: fn() -> u64,
    ) -> Self {
        Self {
            capture,
            panel,
            now_us,
        }
    }
}

impl GattApplication for M4Session<'_> {
    type Response = [u8; 20];

    fn response<'a>(&self, value: &'a [u8], scratch: &'a mut Self::Response) -> &'a [u8] {
        if value == [0xae, 3] {
            self.capture.poll((self.now_us)());
        }
        if self.capture.request(value, scratch) {
            return scratch;
        }
        if value == [0xaf] {
            let panel = self.panel.get();
            scratch[..6].copy_from_slice(&[
                0xaf,
                panel.keys,
                panel.position.slider.unwrap_or(u8::MAX),
                panel.position.wheel.unwrap_or(u8::MAX),
                u8::from(panel.buzzer),
                u8::from(panel.ready),
            ]);
            scratch[6..10].copy_from_slice(&panel.pulses.to_le_bytes());
            return &scratch[..10];
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_read_keeps_release_and_position_distinct_from_echo() {
        let capture = DemoCapture::new();
        let panel = Cell::new(PanelReport::default());
        let app = M4Session::new(&capture, &panel, || 0);
        let mut scratch = [0; 20];
        assert_eq!(
            app.response(&[0xaf], &mut scratch),
            &[0xaf, 0, 255, 255, 0, 0, 0, 0, 0, 0]
        );
        panel.set(PanelReport {
            ready: true,
            keys: 2,
            position: PanelPosition {
                slider: Some(0),
                wheel: Some(95),
            },
            buzzer: true,
            pulses: 0x1234,
        });
        assert_eq!(
            app.response(&[0xaf], &mut scratch),
            &[0xaf, 2, 0, 95, 1, 1, 0x34, 0x12, 0, 0]
        );
        assert_eq!(app.response(&[0xaf, 1], &mut scratch), &[0xaf, 1]);
        assert_eq!(app.response(&[0xae, 1], &mut scratch).len(), 20);
    }

    #[test]
    fn stopping_accounts_for_a_sample_due_in_the_same_pass() {
        let capture = DemoCapture::new();
        let panel = Cell::new(PanelReport::default());
        let app = M4Session::new(&capture, &panel, || 10_000);
        let mut scratch = [0; 20];
        app.response(&[0xae, 1], &mut scratch);
        capture.poll(0);
        let stopped = app.response(&[0xae, 3], &mut scratch);
        assert_eq!(stopped[2..4], [0, 1]);
    }
}
