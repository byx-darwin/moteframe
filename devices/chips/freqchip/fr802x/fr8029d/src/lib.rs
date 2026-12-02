//! FR8029D peripheral drivers.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(all(feature = "boot-watchdog", any(test, target_arch = "arm")))]
pub mod boot_watchdog;
#[cfg(all(feature = "i2c0", any(test, target_arch = "arm")))]
pub mod i2c;
#[cfg(feature = "qspi")]
pub mod qspi;
pub mod radio;
pub mod saradc;

#[cfg(target_arch = "arm")]
pub use fr802x_common::{gpio, pwm};
pub use fr802x_common::{timer0, touchkey};

#[cfg(all(feature = "trng", target_arch = "arm"))]
pub use fr802x_common::trng;
