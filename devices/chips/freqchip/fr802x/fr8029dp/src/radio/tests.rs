use super::{Error, RadioProfile, validate_clock};
use fr802x_common::radio::trim::TRIM_BYTES;

fn record(scale: u16, current: u8, checksum: [u8; 4]) -> [u8; TRIM_BYTES] {
    let mut bytes = [0; TRIM_BYTES];
    bytes[0] = 7;
    bytes[0x86] = 2;
    bytes[0x5c..0x5e].copy_from_slice(&scale.to_le_bytes());
    bytes[0x6c] = current;
    bytes[0x9c..].copy_from_slice(&checksum);
    bytes
}

#[test]
fn requires_both_board_timing_and_the_units_supported_radio_trim() -> Result<(), Error> {
    let valid = record(0x400, 1, 0x5c1a_151d_u32.to_le_bytes());
    let timing = 0x0123_4567;
    for unknown in [0, u32::MAX] {
        assert!(matches!(
            RadioProfile::from_unit(unknown, &valid),
            Err(Error::BoardTiming)
        ));
    }

    let input = RadioProfile::from_unit(timing, &valid)?;
    assert_eq!(input.event_timing(), timing);
    let mut damaged = valid;
    damaged[0x40] ^= 1;
    assert!(matches!(
        RadioProfile::from_unit(timing, &damaged),
        Err(Error::TrimChecksum)
    ));

    let invalid_current = record(0x400, 0x40, 0x0d29_fa88_u32.to_le_bytes());
    assert!(matches!(
        RadioProfile::from_unit(timing, &invalid_current),
        Err(Error::TrimUnsupported)
    ));
    let too_wide_for_the_two_m_register = record(0xfff, 1, 0xb995_36a2_u32.to_le_bytes());
    assert!(matches!(
        RadioProfile::from_unit(timing, &too_wide_for_the_two_m_register),
        Err(Error::TrimUnsupported)
    ));
    Ok(())
}

#[test]
fn refuses_source_or_bus_divider_mismatches() {
    assert_eq!(validate_clock(1 << 8, 1 << 10), Ok(()));
    for bit in [0, 1, 2, 6, 11] {
        assert_eq!(validate_clock(1 << bit, 0), Err(Error::Clock));
    }
    for bit in [0, 1, 2, 3, 8, 9] {
        assert_eq!(validate_clock(0, 1 << bit), Err(Error::Clock));
    }
}
