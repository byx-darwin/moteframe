//! Read-only view of the FR802x factory final-test (FT) record.
//!
//! The family SDK describes the field layout and RF validity flags. Version 2
//! is the supported wire format here. Individual chip backends decide which
//! measurements and ranges they can apply. Callers supply the record bytes.

use core::fmt;

/// Length of the v2 FT record including its trailing little-endian CRC32.
pub const TRIM_BYTES: usize = 0xa0;
const CHECKSUM_OFFSET: usize = TRIM_BYTES - 4;

/// Validation failure for the factory data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// The payload and stored CRC32 differ.
    Checksum,
    /// The record does not declare the supported v2 layout.
    Version,
    /// RX DC, TX modulation or TX power calibration is missing.
    MissingRfFlags,
}

/// Borrowed RF fields from a CRC-checked v2 record with all three RF flags set.
#[derive(Clone, Copy)]
pub struct FactoryRfTrimV2<'a> {
    bytes: &'a [u8; TRIM_BYTES],
}

impl fmt::Debug for FactoryRfTrimV2<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FactoryRfTrimV2").finish_non_exhaustive()
    }
}

impl<'a> FactoryRfTrimV2<'a> {
    /// Validates the record without accessing Flash or programming the modem.
    ///
    /// # Errors
    /// Checks the stored CRC32 first, then the format version and RF flags.
    pub fn parse(bytes: &'a [u8; TRIM_BYTES]) -> Result<Self, RecordError> {
        let mut crc = u32::MAX;
        for &byte in &bytes[..CHECKSUM_OFFSET] {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        let record = Self { bytes };
        if !crc != u32::from_le_bytes(*record.field(CHECKSUM_OFFSET)) {
            return Err(RecordError::Checksum);
        }
        if bytes[0x86] != 2 {
            return Err(RecordError::Version);
        }
        if bytes[0] & 0b111 != 0b111 {
            return Err(RecordError::MissingRfFlags);
        }
        Ok(record)
    }

    // Each caller uses a fixed-size field at a known offset in this layout.
    fn field<const N: usize>(&self, offset: usize) -> &'a [u8; N] {
        &self.bytes[offset..].as_chunks::<N>().0[0]
    }

    /// Raw VCO modulation gain selector.
    #[must_use]
    pub fn kvco(&self) -> u8 {
        self.bytes[0x2f]
    }

    /// Measured RX DC offset for each gain slot.
    #[must_use]
    pub fn rx_dc(&self) -> &'a [u8; 32] {
        self.field(0x3c)
    }

    /// All eight TX modulation scale measurements as stored, in little-endian pairs.
    #[must_use]
    pub fn tx_modulation_scales_le(&self) -> &'a [[u8; 2]] {
        self.field::<16>(0x5c).as_chunks::<2>().0
    }

    /// All eight TX modulation DAC currents, in record order.
    #[must_use]
    pub fn tx_modulation_currents(&self) -> &'a [u8; 8] {
        self.field(0x6c)
    }

    /// Raw TX power table entries.
    #[must_use]
    pub fn tx_power_steps(&self) -> &'a [u8; 16] {
        self.field(0x74)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::{FactoryRfTrimV2, RecordError, TRIM_BYTES};

    // CRCs for these synthetic records were calculated independently with zlib.
    fn record(flags: u8, version: u8, crc: u32) -> [u8; TRIM_BYTES] {
        let mut bytes = [0; TRIM_BYTES];
        bytes[0] = flags;
        bytes[0x86] = version;
        bytes[0x2f] = 5;
        bytes[0x3c] = 0x12;
        bytes[0x5b] = 0x34;
        for band in 0..8_u8 {
            let offset = 0x5c + 2 * usize::from(band);
            let scale = 0x321 + 0x22 * u16::from(band);
            bytes[offset..offset + 2].copy_from_slice(&scale.to_le_bytes());
            bytes[0x6c + usize::from(band)] = 0x10 + band;
        }
        bytes[0x83] = 31;
        bytes[0x9c..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn exposes_each_recorded_band_without_transforming_it() -> Result<(), RecordError> {
        let bytes = record(0x87, 2, 0xa165_1dc8);
        let trim = FactoryRfTrimV2::parse(&bytes)?;
        assert_eq!(trim.kvco(), 5);
        assert_eq!((trim.rx_dc()[0], trim.rx_dc()[31]), (0x12, 0x34));
        assert_eq!(trim.tx_power_steps()[15], 31);
        assert_eq!(
            trim.tx_modulation_scales_le()
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<std::vec::Vec<_>>(),
            [0x321, 0x343, 0x365, 0x387, 0x3a9, 0x3cb, 0x3ed, 0x40f]
        );
        assert_eq!(
            trim.tx_modulation_currents(),
            &[0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17]
        );
        assert_eq!(std::format!("{trim:?}"), "FactoryRfTrimV2 { .. }");
        Ok(())
    }

    #[test]
    fn rejects_missing_measurements_and_checks_integrity_before_layout() {
        for (flags, crc) in [
            (0x86, 0xbc38_d38c),
            (0x85, 0x9bde_8140),
            (0x83, 0xd412_24d8),
        ] {
            assert_eq!(
                FactoryRfTrimV2::parse(&record(flags, 2, crc)).err(),
                Some(RecordError::MissingRfFlags)
            );
        }
        let mut older = record(0x80, 1, 0xca8c_db54);
        assert_eq!(
            FactoryRfTrimV2::parse(&older).err(),
            Some(RecordError::Version)
        );
        older[0x3c] ^= 1;
        assert_eq!(
            FactoryRfTrimV2::parse(&older).err(),
            Some(RecordError::Checksum)
        );
    }
}
