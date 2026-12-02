//! Integrity envelope for the board's provisioned BLE maintenance identity.

/// Wire length, including the final separately programmed commit marker.
pub const RECORD_BYTES: usize = 132;

/// Check the format version, completed write and integrity of all credential fields.
/// Authenticity comes from the board's independently protected provisioning region.
#[must_use]
pub fn is_committed(bytes: &[u8; RECORD_BYTES]) -> bool {
    bytes[..4] == *b"M26A"
        && bytes[122..124] == [1, 0]
        && bytes[128..] == *b"DONE"
        && (!moteframe_ota::crc_update(u32::MAX, &bytes[..124])).to_le_bytes() == bytes[124..128]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn complete() -> [u8; RECORD_BYTES] {
        let mut bytes = [0xa5; RECORD_BYTES];
        bytes[..4].copy_from_slice(b"M26A");
        bytes[122..124].copy_from_slice(&[1, 0]);
        let crc = !moteframe_ota::crc_update(u32::MAX, &bytes[..124]);
        bytes[124..128].copy_from_slice(&crc.to_le_bytes());
        bytes[128..].copy_from_slice(b"DONE");
        bytes
    }
    #[test]
    fn every_incomplete_factory_record_and_every_single_bit_change_are_rejected() {
        let bytes = complete();
        assert!(is_committed(&bytes));
        for end in 0..RECORD_BYTES {
            let mut partial = [0xff; RECORD_BYTES];
            partial[..end].copy_from_slice(&bytes[..end]);
            assert!(
                !is_committed(&partial),
                "accepted truncated record at {end}"
            );
        }
        for bit in 0..RECORD_BYTES * 8 {
            let mut wrong = bytes;
            wrong[bit / 8] ^= 1 << (bit % 8);
            assert!(!is_committed(&wrong), "accepted changed bit {bit}");
        }
    }
}
