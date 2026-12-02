//! FR8029D I²C0 master on PA0/PA1 with open-drain recovery.

#[cfg(target_arch = "arm")]
pub use fr802x_common::i2c::{I2c0Pa0Pa1 as I2c0, I2c0Pins};
pub use fr802x_common::i2c::{MAX_PHASE_BYTES, TIMEOUT_US};
