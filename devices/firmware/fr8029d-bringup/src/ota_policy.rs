// Shared with the firmware build script, which only needs manifest generation.
#[allow(
    unused_imports,
    reason = "the target boot journal uses incremental CRC"
)]
pub(crate) use moteframe_ota::crc_update;
#[cfg(feature = "ota-v1")]
pub use moteframe_ota::manifest;
