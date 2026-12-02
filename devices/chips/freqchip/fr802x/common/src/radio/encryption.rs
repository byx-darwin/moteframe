//! FR8029D connection control fields for the baseband CCM engine.

/// Offset of the cipher enable bits in the current connection control record.
pub const LINK_CONTROL: usize = 0x02;
/// Enable inbound decryption/MIC verification (ROM 0x29a5c).
pub const RX_ENABLE: u16 = 1 << 1;
/// Enable outbound CCM encryption (ROM 0x2a724).
pub const TX_ENABLE: u16 = 1 << 2;
/// First halfword of key, IV, and two hardware-managed 39-bit packet counters.
pub const KEY_OFFSET: usize = 0x3c;
/// MIC failure on a CRC-valid, non-repeated RX descriptor (ROM 0x28a98).
pub const RX_MIC_ERROR: u16 = 1 << 4;
/// Number of MIC octets counted by both on-air length fields.
pub const MIC_BYTES: u8 = 4;

/// Encode the session in exchange-memory order, matching FR8029D ROM 0x28308.
/// Both arguments are in Bluetooth least-significant-octet-first order.
#[must_use]
pub fn session_record(key_le: &[u8; 16], iv_le: &[u8; 8]) -> [u16; 18] {
    let mut words = [0; 18];
    for (word, pair) in words[..8]
        .iter_mut()
        .zip(key_le.as_chunks::<2>().0.iter().rev())
    {
        *word = u16::from_be_bytes(*pair);
    }
    for (word, pair) in words[8..12].iter_mut().zip(iv_le.as_chunks::<2>().0) {
        *word = u16::from_le_bytes(*pair);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_key_msb_first_iv_lsb_first_and_resets_both_packet_counters() {
        let key_le = core::array::from_fn(|n| n as u8);
        let iv_le = [0xab, 0xcd, 0xef, 0x12, 0x34, 0x56, 0x78, 0x90];
        assert_eq!(
            session_record(&key_le, &iv_le),
            [
                0x0e0f, 0x0c0d, 0x0a0b, 0x0809, 0x0607, 0x0405, 0x0203, 0x0001, 0xcdab, 0x12ef,
                0x5634, 0x9078, 0, 0, 0, 0, 0, 0
            ]
        );
    }
}
