//! Version-2 factory RF trim from the Puya P25Q80 security region.

pub use fr802x_common::factory_trim::TRIM_BYTES;
use fr802x_common::factory_trim::{FactoryRfTrimV2, RecordError};

/// Per-unit RF calibration required by the cold-start probe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RadioTrim {
    /// TX VCO gain selector.
    pub kvco: u8,
    /// Split RF synthesizer trim for the two analog configuration bytes.
    pub synthesizer_trim: u8,
    /// RX analog bias trim.
    pub rx_bias_trim: u8,
    /// RX DC offset for each gain slot.
    pub rx_dc: [u8; 32],
    /// Measured TX modulation scale.
    pub tx_modulation_scale: u16,
    /// Measured TX modulation DAC current.
    pub tx_modulation_current: u8,
    /// Calibrated PA control steps.
    pub tx_power_steps: [u8; 16],
}

/// Factory data cannot be used for the supported RF mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrimError {
    /// The stored CRC did not match the payload.
    Checksum,
    /// The record belongs to a different factory layout.
    Version,
    /// TX or RX measurements are missing or outside the supported range.
    UnsupportedCalibration,
}

impl RadioTrim {
    /// Gain selector for both three-bit VCO modulation fields.
    #[must_use]
    pub const fn tx_kvco_fields(&self) -> u8 {
        (self.kvco << 4) | self.kvco
    }

    /// Expand the v2 reference measurement into the FR8029D modem's
    /// eight (1M, 2M) scale entries. Both banks use unsigned Q1.15 ratios.
    pub fn tx_modulation_bands(&self) -> impl Iterator<Item = (u16, u16)> {
        const RATIOS: [(u16, u16); 8] = [
            (0x44fb, 0x87e0),
            (0x4288, 0x830d),
            (0x41f5, 0x81eb),
            (0x40fb, 0x8000),
            (0x40e8, 0x7fda),
            (0x401c, 0x7e46),
            (0x3f3c, 0x7c8d),
            (0x3dc2, 0x79a6),
        ];
        let measured = u32::from(self.tx_modulation_scale);
        RATIOS.into_iter().map(move |(one_m, two_m)| {
            let scale =
                |ratio| u16::try_from((measured * u32::from(ratio)) >> 15).unwrap_or(u16::MAX);
            (scale(one_m), scale(two_m))
        })
    }

    /// Verifies and extracts the version-2 RF measurements.
    ///
    /// # Errors
    /// Returns an error for a corrupt record or an unsupported calibration.
    pub fn parse(bytes: &[u8; TRIM_BYTES]) -> Result<Self, TrimError> {
        let record = FactoryRfTrimV2::parse(bytes).map_err(|error| match error {
            RecordError::Checksum => TrimError::Checksum,
            RecordError::Version => TrimError::Version,
            RecordError::MissingRfFlags => TrimError::UnsupportedCalibration,
        })?;
        let kvco = record.kvco();
        let scales = record.tx_modulation_scales_le();
        let tx_modulation_scale = u16::from_le_bytes(scales[0]);
        let currents = record.tx_modulation_currents();
        let tx_modulation_current = currents[0];
        if kvco > 7
            || !(1..=0x0fff).contains(&tx_modulation_scale)
            || tx_modulation_current == 0
            || tx_modulation_current == u8::MAX
            || scales[1..].iter().any(|&scale| scale != [0; 2])
            || currents[1..].iter().any(|&current| current != 0)
            || record.tx_power_steps().iter().any(|&step| step > 31)
        {
            return Err(TrimError::UnsupportedCalibration);
        }

        Ok(Self {
            kvco,
            synthesizer_trim: bytes[0x39],
            rx_bias_trim: bytes[0x3a],
            rx_dc: *record.rx_dc(),
            tx_modulation_scale,
            tx_modulation_current,
            tx_power_steps: *record.tx_power_steps(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{FactoryRfTrimV2, RadioTrim, TRIM_BYTES, TrimError};

    #[test]
    fn per_band_factory_measurements_are_outside_the_single_reference_profile() {
        // Independent CRCs for synthetic records with a second scale or current.
        for (offset, crc) in [(0x5e, 0xfdd5_5318_u32), (0x6d, 0x9861_8373)] {
            let mut bytes = [0; TRIM_BYTES];
            bytes[0] = 7;
            bytes[0x86] = 2;
            bytes[0x5c] = 1;
            bytes[0x6c] = 1;
            bytes[offset] = 2;
            bytes[0x9c..].copy_from_slice(&crc.to_le_bytes());
            assert!(FactoryRfTrimV2::parse(&bytes).is_ok());
            assert_eq!(
                RadioTrim::parse(&bytes),
                Err(TrimError::UnsupportedCalibration)
            );
        }
    }
}
