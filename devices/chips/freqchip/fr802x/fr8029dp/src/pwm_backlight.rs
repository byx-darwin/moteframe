//! Optional PWM backlight on a checked QFN68 route.

pub use fr802x_common::pwm::{ActiveLevel, BacklightConfig};

#[cfg(target_arch = "arm")]
#[allow(unsafe_code)]
mod device {
    use super::BacklightConfig;
    use crate::board_resources::{Pad, Pwm4Route, output_pads};
    use fr802x_common::pwm::{Backlight, BacklightError};

    /// PWM or pad setup failed.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Error {
        /// Controller settings could not be applied or read back.
        Pwm(BacklightError),
        /// A selected pad field did not read back.
        Pad,
    }

    /// PWM4 backlight configured on the board's selected pad.
    #[derive(Debug)]
    pub struct Pwm4Backlight(Backlight);

    impl Pwm4Route {
        /// Configure PWM4 at brightness zero and then select the route.
        ///
        /// # Safety
        /// Exclusively own the declared pad, PWM unit and its clock. Provide a
        /// running 24 MHz source and a matching `critical-section` backend.
        /// Keep the circuit inactive before PWM takes over, including during
        /// board reset or loss of the PWM clock. Serialize other changes to the
        /// same pad, clock and PWM registers with this backend.
        ///
        /// # Errors
        /// Returns PWM setup or pad readback failure. If pad setup fails,
        /// attempts to restore the modified fields and keeps PWM4 inactive.
        pub unsafe fn claim(self, config: BacklightConfig) -> Result<Pwm4Backlight, Error> {
            critical_section::with(|_| {
                // SAFETY: The caller retains the verified hardware ownership.
                let output = unsafe { Backlight::claim(config) }.map_err(Error::Pwm)?;
                let pad = match self {
                    Self::Pa4 => Pad::A(4),
                    Self::Pb4 => Pad::B(4),
                    Self::Pc4 => Pad::C(4),
                };
                if !output_pads::configure([pad], 5) {
                    return Err(Error::Pad);
                }
                Ok(Pwm4Backlight(output))
            })
        }
    }

    impl Pwm4Backlight {
        /// Apply a level from 0 (off) to 255 (full brightness).
        ///
        /// # Errors
        /// Returns a lost clock or PWM readback failure. The board can hold
        /// the light off electrically while reinitializing a failed route.
        pub fn set_level(&mut self, level: u8) -> Result<(), Error> {
            critical_section::with(|_| {
                // SAFETY: The route owns this channel and its shared access.
                unsafe { self.0.set_level(level) }.map_err(Error::Pwm)
            })
        }
    }
}

#[cfg(target_arch = "arm")]
pub use device::{Error, Pwm4Backlight};
