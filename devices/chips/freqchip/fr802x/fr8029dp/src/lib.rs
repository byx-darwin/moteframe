//! FR8029DP-specific peripherals.
#![no_std]
#![cfg_attr(not(target_arch = "arm"), forbid(unsafe_code))]
#![deny(
    unsafe_code,
    unsafe_op_in_unsafe_fn,
    clippy::undocumented_unsafe_blocks
)]

pub mod board_resources;

#[cfg(feature = "psram")]
pub mod psram;

#[cfg(feature = "spi-master")]
pub use fr802x_common::spi;

#[cfg(feature = "pwm-backlight")]
pub mod pwm_backlight;

/// I²C0 routes, hardware claims and transaction budget for board use.
#[cfg(feature = "i2c0")]
pub mod i2c {
    #[cfg(target_arch = "arm")]
    pub use fr802x_common::i2c::{I2c0Pa0Pa1, I2c0Pb0Pb1, I2c0Pins};
    pub use fr802x_common::i2c::{MAX_PHASE_BYTES, TIMEOUT_US, TransferBudget};

    #[cfg(target_arch = "arm")]
    #[allow(unsafe_code)]
    mod claim {
        use super::{I2c0Pa0Pa1, I2c0Pb0Pb1, I2c0Pins};
        use crate::board_resources::{I2c0Pa0Pa1Route, I2c0Pb0Pb1Route};

        impl I2c0Pa0Pa1Route {
            /// Initialize I²C0 on the same PA0/PA1 pads returned by `resources`.
            ///
            /// # Safety
            /// Own I²C0 and both pads, disable overlapping functions, and provide
            /// external pull-ups, a 24 MHz peripheral clock, a running microsecond
            /// counter and the board's critical-section implementation.
            #[must_use]
            pub unsafe fn claim(self) -> I2c0Pa0Pa1 {
                // SAFETY: The caller owns this route and upholds the common I²C contract.
                unsafe { I2c0Pa0Pa1::new(I2c0Pins::Pa0Pa1) }
            }
        }

        impl I2c0Pb0Pb1Route {
            /// Initialize I²C0 on the same PB0/PB1 pads returned by `resources`.
            ///
            /// # Safety
            /// Own I²C0 and both pads, disable overlapping functions, and provide
            /// external pull-ups, a 24 MHz peripheral clock, a running microsecond
            /// counter and the board's critical-section implementation.
            #[must_use]
            pub unsafe fn claim(self) -> I2c0Pb0Pb1 {
                // SAFETY: The caller owns this route and upholds the common I²C contract.
                unsafe { I2c0Pb0Pb1::new() }
            }
        }
    }
}

#[cfg(any(feature = "radio-scan", feature = "radio-peripheral"))]
pub mod radio;

#[cfg(feature = "qspi-ota")]
pub use fr802x_common::qspi;

#[cfg(all(feature = "boot-power-check", target_arch = "arm"))]
pub use fr802x_common::boot_power;

#[cfg(all(feature = "boot-supervisor", target_arch = "arm"))]
pub use fr802x_common::boot_watchdog;
