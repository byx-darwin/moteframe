#![cfg(feature = "radio")]

use fr8026d_chip::radio::{Error, RadioProfile, validate_clock, validate_unit};

fn record(offset: usize, value: u8, crc: u32) -> [u8; 160] {
    let mut bytes = [0; 160];
    bytes[0] = 7;
    bytes[0x86] = 2;
    bytes[0x6c] = 0x20;
    bytes[0x5d] = 8;
    bytes[offset] = value;
    bytes[156..].copy_from_slice(&crc.to_le_bytes());
    bytes
}

#[test]
fn timing_is_explicit_and_never_inherited_from_another_board() {
    for text in [
        None,
        Some(""),
        Some("0x1234"),
        Some("1234567"),
        Some("00000000"),
        Some("ffffffff"),
        Some("gggggggg"),
    ] {
        assert_eq!(
            RadioProfile::from_board_timing(text),
            Err(Error::BoardProfile)
        );
    }
    assert_eq!(
        RadioProfile::from_board_timing(Some("013a00d8")).map(RadioProfile::event_timing),
        Ok(0x013a00d8)
    );
}

#[test]
fn cold_start_requires_undivided_24_mhz_and_apb0() {
    assert_eq!(validate_clock(0, 0), Ok(()));
    for bit in [0, 1, 2, 6, 11] {
        assert_eq!(validate_clock(1 << bit, 0), Err(Error::Clock));
    }
    for bit in [0, 1, 2, 3, 8, 9] {
        assert_eq!(validate_clock(0, 1 << bit), Err(Error::Clock));
    }
}

#[test]
fn single_reference_populates_both_phy_banks_without_truncation() -> Result<(), Error> {
    let bytes = record(0, 7, 0xcbe6_8a57);
    let trim = validate_unit(&bytes)?;
    let bands: Vec<_> = trim.tx_modulation_bands().collect();
    assert_eq!(bands.len(), 8);
    assert_eq!(bands[0], (0x44f, 0x87e));
    assert_eq!(bands[7], (0x3dc, 0x79a));
    Ok(())
}

#[test]
fn field_widths_layout_crc_and_all_three_measurements_are_mandatory() {
    // In-range reference fields can still overflow or vanish when expanded
    // into one of the actual 12-bit hardware values.
    for (reference, crc) in [(0x0fff_u16, 0x5fdd_58fa), (1, 0xacdb_fbe1)] {
        let mut bytes = record(0, 7, crc);
        bytes[0x5c..0x5e].copy_from_slice(&reference.to_le_bytes());
        assert_eq!(validate_unit(&bytes), Err(Error::UnsupportedTrim));
    }
    for (offset, value, crc, error) in [
        (0, 3, 0xbe91_b347, Error::UnsupportedTrim),
        (0x86, 1, 0xf29e_2717, Error::UnsupportedTrim),
        (0x6c, 0x40, 0x7c9d_0b9a, Error::UnsupportedTrim),
        (0x6d, 1, 0xa29f_8132, Error::UnsupportedTrim),
        (0x5d, 0xf1, 0x1874_7685, Error::UnsupportedTrim),
        (0x74, 32, 0xf959_8bea, Error::UnsupportedTrim),
        (0x2f, 8, 0x56b0_1ee2, Error::UnsupportedTrim),
        (0, 7, 0, Error::Checksum),
    ] {
        assert_eq!(validate_unit(&record(offset, value, crc)), Err(error));
    }
}
