//! PWM4 configuration for a board-controlled backlight and existing fixed waveforms.

use core::num::NonZeroU32;

#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(target_arch = "arm")]
pub use hardware::{
    Backlight, BacklightError, initialize_channel4, initialize_pa4, set_channel4, set_pa4,
};

const SOURCE_HZ: u32 = 24_000_000;
const MAX_PERIOD_TICKS: u32 = 1 << 16;
const MIN_PERIOD_TICKS: u32 = 256;

/// Electrical level that turns the board's backlight on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActiveLevel {
    /// A high level lights the panel.
    High,
    /// A low level lights the panel.
    Low,
}

/// PWM timing for a backlight using the 24 MHz peripheral source.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BacklightConfig {
    prescale: u32,
    period: u32,
    active: ActiveLevel,
}

impl BacklightConfig {
    /// Choose a carrier at or below the limit with at least 256 ticks per period.
    /// Call with the limit of the panel's external backlight circuit.
    #[must_use]
    pub const fn new(limit_hz: NonZeroU32, active: ActiveLevel) -> Self {
        let ticks = SOURCE_HZ.div_ceil(limit_hz.get());
        let ticks = if ticks < MIN_PERIOD_TICKS {
            MIN_PERIOD_TICKS
        } else {
            ticks
        };
        let divisor = ticks.div_ceil(MAX_PERIOD_TICKS);
        Self {
            prescale: divisor - 1,
            period: ticks.div_ceil(divisor) - 1,
            active,
        }
    }

    /// Actual carrier frequency in hertz, rounded up.
    #[must_use]
    pub const fn frequency_hz(self) -> u32 {
        SOURCE_HZ.div_ceil((self.prescale + 1) * (self.period + 1))
    }

    #[cfg(any(target_arch = "arm", test))]
    const fn drive(self, level: u8) -> Drive {
        let active_high = matches!(self.active, ActiveLevel::High);
        match level {
            0 => Drive::Static(!active_high),
            255 => Drive::Static(active_high),
            level => {
                let ticks = self.period + 1;
                let active_ticks = (ticks * level as u32).div_ceil(255);
                Drive::FallingEdge(if active_high {
                    active_ticks
                } else {
                    ticks - active_ticks
                })
            }
        }
    }
}

#[cfg(any(target_arch = "arm", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Drive {
    Static(bool),
    FallingEdge(u32),
}

#[cfg(test)]
mod tests {
    use super::{ActiveLevel, BacklightConfig, Drive};
    use core::num::NonZeroU32;

    #[test]
    fn backlight_endpoints_are_static_at_either_polarity() {
        let limit = NonZeroU32::new(2_000).unwrap();
        let high = BacklightConfig::new(limit, ActiveLevel::High);
        let low = BacklightConfig::new(limit, ActiveLevel::Low);
        assert_eq!(high.drive(0), Drive::Static(false));
        assert_eq!(high.drive(255), Drive::Static(true));
        assert_eq!(low.drive(0), Drive::Static(true));
        assert_eq!(low.drive(255), Drive::Static(false));
        assert_eq!(high.drive(1), Drive::FallingEdge(48));
        assert_eq!(high.drive(128), Drive::FallingEdge(6_024));
        assert_eq!(low.drive(128), Drive::FallingEdge(5_976));
        assert_eq!(low.drive(254), Drive::FallingEdge(47));
    }

    #[test]
    fn backlight_frequency_keeps_enough_ticks_and_never_overshoots() {
        let fast = BacklightConfig::new(NonZeroU32::MAX, ActiveLevel::High);
        assert_eq!(fast.frequency_hz(), 93_750);
        assert_eq!(fast.drive(254), Drive::FallingEdge(255));
        let slow = BacklightConfig::new(NonZeroU32::MIN, ActiveLevel::High);
        assert_eq!(slow.frequency_hz(), 1);
        assert!(slow.prescale > 0 && slow.period <= u32::from(u16::MAX));
        assert!(matches!(slow.drive(128), Drive::FallingEdge(edge) if edge > 32_000));
    }
}
