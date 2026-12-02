//! FR8026D QFN32 chip support.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "jedec")]
pub mod flash;

#[cfg(feature = "factory-trim")]
pub use fr802x_common::factory_trim;

#[cfg(all(feature = "i2c", target_arch = "arm"))]
pub mod i2c {
    //! I²C masters on the fixed QFN32 port B routes.
    pub use fr802x_common::i2c::{I2c0Pb0Pb1 as I2c0, I2c1Pb2Pb3 as I2c1};
}

#[cfg(all(feature = "trng", target_arch = "arm"))]
pub use fr802x_common::trng;
