use core::ops::Range;

/// CPU base address of the reference memory-mapped NOR.
pub const XIP_BASE: u32 = 0x1000_0000;
/// ROM boot header and installation marker area.
pub const ROM: Range<u32> = 0..0x2000;
/// Fixed XIP span of the signed boot supervisor.
pub const SUPERVISOR: Range<u32> = ROM.end..0x0_e000;
pub const SLOT_A: Range<u32> = 0x8_0000..0xb_6000;
pub const SLOT_B: Range<u32> = 0x4_2000..0x7_8000;
pub const LAYOUT_VERSION: u16 = 2;
pub const CLASS: [u8; 16] = *b"MoteFR8029DP-EV1";
pub const IDENTITY_BYTES: usize = 32;
/// Tag and version for the signed unit-start profile.
pub const UNIT_PROFILE_TAG: [u8; 4] = *b"DPF\x01";
/// Four-byte tag, timing word, radio address and factory record SHA-256.
pub const UNIT_PROFILE_BYTES: usize = 46;
/// Fixed offset in the second application page for the advertised OTA identity.
pub const APP_OTA_DEVICE_OFFSET: usize = 0x1c0;
/// Tag for the signed record containing the OTA advertisement's device ID.
pub const OTA_DEVICE_TAG: [u8; 4] = *b"DPD1";
/// Four-byte tag and eight-byte device ID in advertisement order.
pub const OTA_DEVICE_RECORD_BYTES: usize = 12;
