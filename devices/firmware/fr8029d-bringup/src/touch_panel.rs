//! Position detection for the three-electrode linear and circular controls.

const CALIBRATION_SCANS: u8 = 16;
const STALE_US: u32 = 25_000;
const WHEEL_SECTOR: u32 = 32;
const WHEEL_STEPS: u32 = 3 * WHEEL_SECTOR;

/// Positions in scan order. A released control has no position.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PanelPosition {
    /// Linear position in `0..=100`, from PC7 through PC8 to PC9.
    pub slider: Option<u8>,
    /// Circular position in `0..=95`, from PB14 through PC0 to PB15.
    pub wheel: Option<u8>,
}

/// Idle calibration and position tracking for the EVB slider and wheel.
#[derive(Debug, Default)]
pub struct TouchPanel {
    electrodes: [Electrode; 6],
}

#[derive(Debug, Default)]
struct Electrode {
    reference: u32,
    last_valid_us: u32,
    strength: u32,
    calibration: u8,
}

impl Electrode {
    #[inline(never)]
    fn update(&mut self, sample: Option<u16>, now_us: u32) -> u32 {
        if now_us.wrapping_sub(self.last_valid_us) >= STALE_US {
            self.strength = 0;
        }
        let Some(sample) = sample.filter(|sample| *sample != 0 && *sample != u16::MAX) else {
            return self.strength;
        };
        self.last_valid_us = now_us;
        let raw = u32::from(sample);
        if self.calibration < CALIBRATION_SCANS {
            self.calibration += 1;
            self.reference += raw;
            return 0;
        }

        // The 16-sample sum retains sub-count precision when tracking idle drift.
        let baseline = self.reference / u32::from(CALIBRATION_SCANS);
        let delta = baseline.saturating_sub(raw);
        let threshold = if self.strength == 0 { 3 } else { 2 };
        if delta * 100 >= baseline * threshold {
            self.strength = (delta << 8) / baseline;
        } else {
            self.strength = 0;
            if baseline.abs_diff(raw) * 100 <= baseline {
                self.reference = self.reference + raw - baseline;
            }
        }
        self.strength
    }
}

impl TouchPanel {
    /// Advance one scan. Pass `None` when a new scan was unavailable.
    ///
    /// Keep the controls untouched for their first 16 valid scans. Invalid or
    /// missing readings expire the previous contact after 25 ms. `now_us` is
    /// the low 32 bits of a monotonic microsecond clock.
    pub fn update(&mut self, raw: Option<[u16; 6]>, now_us: u32) -> PanelPosition {
        let samples = raw.map_or([None; 6], |samples| samples.map(Some));
        let [left, center, right, first, second, third] =
            core::array::from_fn(|index| self.electrodes[index].update(samples[index], now_us));
        PanelPosition {
            slider: slider_position(left, center, right),
            wheel: wheel_position([first, second, third]),
        }
    }
}

fn slider_position(left: u32, center: u32, right: u32) -> Option<u8> {
    let total = left + center + right;
    let scaled = center * 50 + right * 100 + (total / 2);
    u8::try_from(scaled.checked_div(total)?).ok()
}

fn wheel_position(strengths: [u32; 3]) -> Option<u8> {
    let [first, second, third] = strengths;
    let strongest = if first >= second && first >= third {
        0
    } else {
        usize::from(third > second) + 1
    };
    let peak = strengths[strongest];
    if peak == 0 {
        return None;
    }
    let previous = strengths[(strongest + 2) % 3];
    let next = strengths[(strongest + 1) % 3];
    let center = u32::try_from(strongest).ok()? * WHEEL_SECTOR;
    // Interpolate along the stronger adjacent segment, including the segment
    // across the wrap boundary. The weakest electrode cannot influence it.
    let neighbour = previous.max(next);
    let total = peak + neighbour;
    let offset = (neighbour * WHEEL_SECTOR + total / 2) / total;
    let position = if next >= previous {
        center + offset
    } else {
        center + WHEEL_STEPS - offset
    };
    u8::try_from(position % WHEEL_STEPS).ok()
}

#[cfg(test)]
mod tests {
    use super::{PanelPosition, TouchPanel};

    const IDLE: [u16; 6] = [1000; 6];

    fn calibrated(now_us: u32) -> TouchPanel {
        let mut panel = TouchPanel::default();
        for scan in 0..16 {
            assert_eq!(
                panel.update(Some(IDLE), now_us.wrapping_add(scan * 5_000)),
                PanelPosition::default(),
            );
        }
        panel
    }

    #[test]
    fn slider_positions_increase_and_release() {
        let mut panel = calibrated(0);
        for (index, (strengths, expected)) in [
            ([900, 1000, 1000], 0),
            ([900, 900, 1000], 25),
            ([1000, 900, 1000], 50),
            ([1000, 900, 900], 75),
            ([1000, 1000, 900], 100),
        ]
        .into_iter()
        .enumerate()
        {
            let [left, middle, right] = strengths;
            let now_us = 80_000 + u32::try_from(index).unwrap() * 5_000;
            let position = panel.update(Some([left, middle, right, 1000, 1000, 1000]), now_us);
            assert_eq!(position.slider, Some(expected));
            assert_eq!(position.wheel, None);
        }
        assert_eq!(panel.update(Some(IDLE), 105_000), PanelPosition::default());
    }

    #[test]
    fn wheel_interpolates_across_the_last_and_first_sectors() {
        let mut panel = calibrated(0);
        let position = panel.update(Some([1000, 1000, 1000, 900, 1000, 900]), 80_000);
        assert_eq!(position.wheel, Some(80));
        let position = panel.update(Some([1000, 1000, 1000, 900, 1000, 1000]), 85_000);
        assert_eq!(position.wheel, Some(0));
        let position = panel.update(Some([1000, 1000, 1000, 900, 900, 1000]), 90_000);
        assert_eq!(position.wheel, Some(16));
    }

    #[test]
    fn invalid_electrode_does_not_prevent_calibration_of_other_controls() {
        let mut panel = TouchPanel::default();
        for scan in 0..16 {
            panel.update(Some([0, 1200, 1000, 1000, 1000, u16::MAX]), scan * 5_000);
        }
        let position = panel.update(Some([0, 1080, 1000, 1000, 900, u16::MAX]), 80_000);
        assert_eq!(position.slider, Some(50));
        assert_eq!(position.wheel, Some(32));
    }

    #[test]
    fn missing_or_invalid_samples_expires_previous_contact_across_clock_wrap() {
        let now = u32::MAX - 10_000;
        let mut panel = calibrated(now.wrapping_sub(80_000));
        let active = panel.update(Some([1000, 1000, 900, 1000, 1000, 900]), now);
        assert_eq!(
            active,
            PanelPosition {
                slider: Some(100),
                wheel: Some(64)
            },
        );
        assert_eq!(panel.update(None, now.wrapping_add(20_000)), active);
        assert_eq!(
            panel.update(
                Some([1000, 1000, 0, 1000, 1000, u16::MAX]),
                now.wrapping_add(25_000)
            ),
            PanelPosition::default(),
        );
    }
}
