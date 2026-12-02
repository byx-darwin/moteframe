//! Peripheral blocks shared by the FR802x register map.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "factory-trim")]
pub mod factory_trim;
#[cfg(all(feature = "gpio", target_arch = "arm"))]
pub mod gpio;
#[cfg(feature = "i2c")]
pub mod i2c;
#[cfg(all(feature = "pmu", target_arch = "arm"))]
pub mod pmu;
#[cfg(all(feature = "pwm", target_arch = "arm"))]
pub mod pwm;
#[cfg(feature = "timer0")]
pub mod timer0;
#[cfg(feature = "touchkey")]
pub mod touchkey;
#[cfg(all(feature = "trng", any(test, target_arch = "arm")))]
pub mod trng;

#[cfg(feature = "battery")]
pub mod battery;
#[cfg(all(feature = "boot-watchdog", any(test, target_arch = "arm")))]
pub mod boot_watchdog;
#[cfg(feature = "qspi")]
pub mod qspi;
#[cfg(feature = "radio-records")]
pub mod radio;
#[cfg(feature = "saradc")]
pub mod saradc;
