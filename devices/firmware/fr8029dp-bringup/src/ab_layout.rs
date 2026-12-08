//! Candidate FR8029DP reference partition and exact linked image identity.
pub use super::ab_ranges::{
    APP_OTA_DEVICE_OFFSET, OTA_DEVICE_RECORD_BYTES, OTA_DEVICE_TAG, UNIT_PROFILE_BYTES,
    UNIT_PROFILE_TAG,
};
pub use super::ab_ranges::{CLASS, IDENTITY_BYTES, LAYOUT_VERSION, ROM, SUPERVISOR, XIP_BASE};
use super::ab_ranges::{SLOT_A, SLOT_B};
use core::ops::Range;

/// Size of the reference 8 Mbit NOR.
pub const FLASH_BYTES: u32 = 1 << 20;
/// Physical erase and ownership granularity of the reference NOR.
pub const SECTOR_BYTES: u32 = 4096;
/// Full-page program granularity used by the reference OTA receiver.
pub const PAGE_BYTES: u32 = 256;
/// SDK FlashEnv bytes preserved during all A/B operations.
pub const FLASH_ENV: Range<u32> = 0x3_c000..0x4_0000;
/// Persistent product configuration slots.
pub const CONFIG: [Range<u32>; 2] = [FLASH_ENV.end..0x4_1000, 0x4_1000..SLOT_B.start];
/// Two disjoint sectors for the boot journal.
pub const JOURNAL: [Range<u32>; 2] = [0x7_c000..0x7_d000, 0x7_d000..0x7_e000];
/// Number of bytes preceding the application or supervisor identity.
pub const IDENTITY_OFFSET: usize = (16 + 51) * 4;
/// Identity emitted after the supervisor vectors for the offline ROM packer.
pub const SUPERVISOR_IDENTITY: [u8; 24] = {
    let [low, high] = LAYOUT_VERSION.to_le_bytes();
    let mut bytes = [0; 24];
    let (tag, class) = bytes.split_at_mut(8);
    tag.copy_from_slice(&[b'D', b'P', b'B', b'S', low, high, 0, 0]);
    class.copy_from_slice(&CLASS);
    bytes
};
/// Bytes of the uncompressed SEC1 public key present in a signed upgrade build.
pub const RELEASE_KEY_BYTES: usize = 65;
/// Payload offset of the verification key in a signed A/B application.
pub const APP_RELEASE_KEY_OFFSET: usize = IDENTITY_OFFSET + IDENTITY_BYTES;
/// Payload offset of the optional unit-start radio profile in a signed application.
pub const APP_UNIT_PROFILE_OFFSET: usize = APP_RELEASE_KEY_OFFSET + RELEASE_KEY_BYTES;
/// Payload offset of the verification key in the boot supervisor.
pub const BOOT_RELEASE_KEY_OFFSET: usize = IDENTITY_OFFSET + SUPERVISOR_IDENTITY.len();
/// First executable byte permitted by the reference slot linker.
pub const CODE_OFFSET: u32 = 512;
/// A full vector and identity area plus one Thumb halfword.
pub const MIN_IMAGE_BYTES: u32 = CODE_OFFSET + 2;

/// A fixed application slot of the reference layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Slot {
    /// Slot A.
    A = 1,
    /// Slot B.
    B = 2,
}

impl Slot {
    /// The other slot. OTA stages into this slot.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    /// Physical NOR offsets, ending before the next owner's bytes.
    #[must_use]
    pub const fn range(self) -> Range<u32> {
        match self {
            Self::A => SLOT_A,
            Self::B => SLOT_B,
        }
    }

    /// CPU address of the image's vector table.
    #[must_use]
    pub const fn xip_start(self) -> u32 {
        XIP_BASE + self.range().start
    }

    /// Whether the image fits the complete slot and has space for an entry.
    #[must_use]
    pub const fn fits(self, bytes: u32) -> bool {
        let range = self.range();
        MIN_IMAGE_BYTES <= bytes && bytes <= range.end - range.start
    }
}

/// Application update grant. Journal writes require their own separate grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UpdateArea(Slot);

impl UpdateArea {
    /// Select the opposite slot from an independently confirmed executing slot.
    #[must_use]
    pub const fn from_confirmed(running: Slot) -> Self {
        Self(running.other())
    }

    /// Physical slot that the receiver may stage.
    #[must_use]
    pub const fn slot(self) -> Slot {
        self.0
    }

    /// Check a nonempty read within the inactive image before accessing NOR.
    #[must_use]
    pub fn permits_read(self, address: u32, length: usize) -> bool {
        let region = self.0.range();
        region.contains(&address)
            && length != 0
            && u32::try_from(length).is_ok_and(|size| size <= region.end - address)
    }

    /// Check an aligned, wholly owned erase sector.
    #[must_use]
    pub fn permits_erase(self, address: u32) -> bool {
        address.is_multiple_of(SECTOR_BYTES) && self.permits_read(address, SECTOR_BYTES as usize)
    }

    /// Check an aligned full-page program. The receiver pads its final page.
    #[must_use]
    pub fn permits_program(self, address: u32, length: usize) -> bool {
        address.is_multiple_of(PAGE_BYTES)
            && length == PAGE_BYTES as usize
            && self.permits_read(address, length)
    }
}

/// Scheduler recorded in the linked bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Runtime {
    /// Bare-metal foreground execution.
    BareMetal = 1,
    /// FreeRTOS execution.
    FreeRtos = 2,
}

/// Role profile recorded in the linked bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Role {
    /// Peripheral mode.
    Peripheral = 1,
    /// Central and Peripheral on one radio.
    Dual = 2,
}

/// Identity found inside a bounded, slot-linked image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkedIdentity {
    /// Scheduler of the image.
    pub runtime: Runtime,
    /// BLE profile of the image.
    pub role: Role,
    /// Monotonic sequence selected at compilation.
    pub release: u32,
}

/// Validate the stack and Thumb entry against the recorded image and DP SRAM.
/// The caller must independently authenticate the whole image before executing.
#[must_use]
pub fn validate_vectors(slot: Slot, image_length: u32, vectors: &[u8]) -> bool {
    let Some(first) = vectors.first_chunk::<8>() else {
        return false;
    };
    if !slot.fits(image_length) {
        return false;
    }
    let stack = u32::from_le_bytes([first[0], first[1], first[2], first[3]]);
    let reset = u32::from_le_bytes([first[4], first[5], first[6], first[7]]);
    let start = slot.xip_start();
    stack.is_multiple_of(8)
        && (0x2000_2001..=0x2001_8000).contains(&stack)
        && reset & 1 != 0
        && (start + CODE_OFFSET..=start + image_length - 2).contains(&(reset & !1))
}

/// Decode the in-image identity and check the selected slot, class and layout.
/// This validates compatibility fields. Authenticity comes from the signed digest.
#[must_use]
pub fn read_identity(slot: Slot, fields: &[u8]) -> Option<LinkedIdentity> {
    let fields: &[u8; IDENTITY_BYTES] = fields.try_into().ok()?;
    if fields[..4] != *b"DPAB"
        || fields[4..6] != LAYOUT_VERSION.to_le_bytes()
        || fields[8] != slot as u8
        || fields[9..12] != [0; 3]
        || fields[16..] != CLASS
    {
        return None;
    }
    let runtime = match fields[6] {
        1 => Runtime::BareMetal,
        2 => Runtime::FreeRtos,
        _ => return None,
    };
    let role = match fields[7] {
        1 => Role::Peripheral,
        2 => Role::Dual,
        _ => return None,
    };
    let release = u32::from_le_bytes(fields[12..16].try_into().ok()?);
    (release != 0).then_some(LinkedIdentity {
        runtime,
        role,
        release,
    })
}
