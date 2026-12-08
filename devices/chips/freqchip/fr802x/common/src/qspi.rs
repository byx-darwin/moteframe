//! FR802x QSPI0 operations for the 1 MiB P25Q80 controller profile.

/// CPU address of the first byte in the QSPI XIP window.
pub const XIP_BASE: usize = 0x1000_0000;

/// Physical size of the validated P25Q80 chip.
pub const CAPACITY: u32 = 1 << 20;
/// Independent erase sector size.
pub const SECTOR: usize = 4096;
/// Direct access program granularity used by the snapshot format.
pub const PAGE: usize = 256;

/// Physical Flash or controller precondition failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Geometry, alignment, offset or a protected range conflicts.
    Bounds,
    /// Chip ID or controller profile differs from the supported board.
    Profile,
    /// Unexpected protection or write-enable status.
    Protection,
}

#[cfg(any(target_arch = "arm", test))]
mod boot_protection;

#[cfg(target_arch = "arm")]
mod hardware;

#[cfg(target_arch = "arm")]
pub use hardware::{QspiFlash, command_address, command_end, restore_boot_protection};

#[cfg(all(feature = "factory-trim", any(target_arch = "arm", test)))]
fn read_factory_record(
    out: &mut [u8; crate::factory_trim::TRIM_BYTES],
    mut read: impl FnMut(u32, u32) -> u32,
) {
    // P25Q80 security read: three address bytes, one dummy byte, four result bytes.
    const READ: u32 = 0x48ba_0080;
    for (word, address) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip((0x1000..).step_by(4))
    {
        *word = read(READ, address).to_le_bytes();
    }
}

#[cfg(all(test, feature = "factory-trim"))]
mod tests {
    use super::read_factory_record;
    use crate::factory_trim::TRIM_BYTES;

    #[test]
    fn factory_read_uses_only_the_original_record_and_keeps_low_word_byte_order() {
        let mut result = [0; TRIM_BYTES];
        let mut steps = (0x1000_u32..0x10a0).step_by(4);
        read_factory_record(&mut result, |command, address| {
            assert_eq!(command, 0x48ba_0080);
            assert_eq!(Some(address), steps.next());
            let offset = u8::try_from(address - 0x1000).unwrap();
            u32::from_le_bytes([offset, offset + 1, offset + 2, offset + 3])
        });
        assert_eq!(steps.next(), None);
        assert_eq!(
            result,
            core::array::from_fn(|index| u8::try_from(index).unwrap())
        );
    }
}
