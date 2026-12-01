//! Short, nonblocking feedback for `TouchKey` presses.

/// Tracks `TouchKey` presses and the current buzzer pulse.
#[derive(Debug, Default)]
pub struct BuzzerFeedback {
    keys: u8,
    started_us: Option<u32>,
}

impl BuzzerFeedback {
    const PULSE_US: u32 = 80_000;

    /// Return the buzzer output for the debounced key mask and monotonic time.
    ///
    /// A newly pressed key starts an 80 ms pulse when idle. Presses within
    /// that pulse are consumed without extending it. Use the low 32 bits
    /// of the microsecond clock and service this state while a pulse is on.
    pub fn update(&mut self, keys: u8, now_us: u32) -> bool {
        let newly_pressed = keys & !self.keys != 0;
        self.keys = keys;
        if let Some(start) = self.started_us {
            if now_us.wrapping_sub(start) < Self::PULSE_US {
                return true;
            }
            self.started_us = None;
            return false;
        }
        self.started_us = newly_pressed.then_some(now_us);
        newly_pressed
    }
}

#[cfg(test)]
mod tests {
    use super::BuzzerFeedback;

    #[test]
    fn holding_a_key_cannot_extend_a_pulse() {
        let mut buzzer = BuzzerFeedback::default();
        assert!(!buzzer.update(0, 5_000));
        assert!(buzzer.update(1, 10_000));
        assert!(buzzer.update(1, 89_999));
        assert!(!buzzer.update(1, 90_000));
        assert!(!buzzer.update(1, 100_000));
    }

    #[test]
    fn a_press_during_a_pulse_does_not_extend_it() {
        let mut buzzer = BuzzerFeedback::default();
        assert!(buzzer.update(1, 10_000));
        assert!(buzzer.update(3, 60_000));
        assert!(!buzzer.update(3, 90_000));
    }

    #[test]
    fn mutes_when_a_press_arrives_on_the_expiration_pass() {
        let mut buzzer = BuzzerFeedback::default();
        assert!(buzzer.update(1, 0));
        assert!(buzzer.update(0, 79_999));
        assert!(!buzzer.update(1, 80_000));
        assert!(!buzzer.update(1, 85_000));
    }

    #[test]
    fn a_released_key_can_trigger_again_while_the_other_remains_held() {
        let mut buzzer = BuzzerFeedback::default();
        assert!(buzzer.update(3, 10_000));
        assert!(!buzzer.update(2, 90_000));
        assert!(buzzer.update(3, 95_000));
        assert!(!buzzer.update(3, 175_000));
    }

    #[test]
    fn a_pulse_expires_after_the_clock_wraps() {
        let mut buzzer = BuzzerFeedback::default();
        assert!(buzzer.update(1, u32::MAX - 9_999));
        assert!(buzzer.update(0, 69_999));
        assert!(!buzzer.update(0, 70_000));
    }
}
