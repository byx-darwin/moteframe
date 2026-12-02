#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(any(target_arch = "arm", test))]
mod clock;
#[cfg(target_arch = "arm")]
mod probe;
#[cfg(target_arch = "arm")]
pub use probe::*;

#[cfg(feature = "ble-gatt-ota")]
pub mod ble_ota;
#[cfg(any(feature = "ble-gatt-ota", feature = "product-tools"))]
pub mod credentials;

#[cfg(feature = "product-ota")]
pub mod product;
