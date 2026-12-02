//! FR8029D peripheral drivers.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(all(feature = "boot-watchdog", target_arch = "arm"))]
pub use fr802x_common::boot_watchdog;
#[cfg(all(feature = "i2c0", any(test, target_arch = "arm")))]
pub mod i2c;
#[cfg(feature = "qspi")]
pub use fr802x_common::qspi;
pub mod radio;
#[cfg(feature = "saradc")]
pub use fr802x_common::saradc;

#[cfg(all(feature = "gpio", target_arch = "arm"))]
pub use fr802x_common::gpio;
#[cfg(all(feature = "pwm", target_arch = "arm"))]
pub use fr802x_common::pwm;
#[cfg(feature = "timer0")]
pub use fr802x_common::timer0;
#[cfg(feature = "touchkey")]
pub use fr802x_common::touchkey;

#[cfg(all(feature = "trng", target_arch = "arm"))]
pub use fr802x_common::trng;
