//! SRAM GATT entry for FR8029D.
#![no_std]
#![no_main]

#[cfg(feature = "fr8026d-backend")]
compile_error!("Select --bin fr8026d-ble with fr8026d-radio");
include!("ble_adv_probe.rs");
