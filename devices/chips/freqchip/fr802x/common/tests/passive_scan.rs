//! Passive scan records first exercised against the FR8029D ROM routines.
#![cfg(feature = "radio-scan")]

use core::num::NonZeroU16;
use fr802x_common::radio::scanner::{LegacyPdu, PassiveScanWindow, received_legacy};

const ADDRESS: [u8; 6] = [1, 2, 3, 4, 5, 0xc6];

fn window(slots: u16, cap: NonZeroU16) -> PassiveScanWindow {
    let Some(window) = PassiveScanWindow::new(slots, cap) else {
        panic!("valid fixture window");
    };
    window
}

#[test]
fn passive_record_is_receive_only_and_matches_rom_writes() {
    let mut expected = [0; 74];
    for (offset, value) in [
        (0x00, 0x020a),
        (0x02, 0x0020),
        (0x06, 0x1000),
        (0x08, 0x0201),
        (0x0a, 0x0403),
        (0x0c, 0xc605),
        (0x0e, 0xbed6),
        (0x10, 0x8e89),
        (0x12, 0x5555),
        (0x14, 0x0055),
        (0x18, 0x8027),
        (0x1e, 0x8014),
        (0x30, 0x0014),
        (0x38, 0x4672),
    ] {
        expected[offset / 2] = value;
    }
    let scan = window(20, NonZeroU16::MAX);
    let record = scan.control_record(ADDRESS);
    assert_eq!(record, expected);
    assert_eq!(record[0x24 / 2], 0, "no scan request descriptor");

    let long_window = window(0x4000, NonZeroU16::MAX).control_record(ADDRESS);
    assert_eq!(long_window[0x1e / 2], 0xbfff);
    assert_eq!(long_window[0x30 / 2], 0x4000);
    assert!(PassiveScanWindow::new(3, NonZeroU16::MAX).is_none());
    assert!(PassiveScanWindow::new(0x4001, NonZeroU16::MAX).is_none());
}

#[test]
fn scheduler_encoding_matches_short_long_and_capped_rom_windows() {
    for (slots, event_half_us, duration) in [
        (4, 5000, 0x09c4),
        (20, 25_000, 0x30d4),
        (26, 32_500, 0x3f7a),
        (27, 33_750, 0x8037),
        (40, 50_000, 0x8051),
        (52, 65_000, 0x8069),
        (0x4000, 65_535, 0x8069),
    ] {
        let scan = window(slots, NonZeroU16::MAX);
        assert_eq!(scan.event_half_us(), event_half_us);
        assert_eq!(
            scan.scheduler_slot(0xf1234567, 125),
            Some([0x2802, 0x4567, 0x0123, 499, 0x0054, duration, 0, 0x0f00])
        );
        assert_eq!(scan.scheduler_slot(0, 625), None);
    }
}

#[test]
fn receives_only_complete_legacy_advertising_pdus_owned_by_the_scanner() {
    let mut packet = [0; 37];
    packet[..6].copy_from_slice(&ADDRESS);
    packet[6..9].copy_from_slice(&[2, 1, 6]);
    for (encoding, kind) in [
        (0, LegacyPdu::AdvInd),
        (2, LegacyPdu::AdvNonconnInd),
        (4, LegacyPdu::ScanRsp),
        (6, LegacyPdu::AdvScanInd),
    ] {
        let header = u16::from_le_bytes([0x40 | encoding, 37]);
        let Some(adv) = received_legacy(0, 0, header, &packet) else {
            panic!("valid advertising packet");
        };
        assert_eq!(adv.kind, kind);
        assert_eq!(adv.peer, ADDRESS);
        assert!(adv.random);
        assert_eq!(adv.data, &packet[6..]);
        assert!(received_legacy(0x08, 0, header, &packet).is_none());
        assert!(received_legacy(0, 1, header, &packet).is_none());
        assert!(received_legacy(0, 0, header, &packet[..36]).is_none());
    }
    let Some(directed) = received_legacy(0, 0, 0x0c01, &packet[..12]) else {
        panic!("valid directed advertising packet");
    };
    assert_eq!(directed.kind, LegacyPdu::AdvDirectInd);
    assert!(!directed.random);
    assert!(directed.data.is_empty());
    for header in [0x0c07, 0x0c05, 0x0c03, 0x2501, 0x2600, 0x0500] {
        assert!(received_legacy(0, 0, header, &packet).is_none());
    }
}

#[test]
fn connectable_advertising_budgets_full_payload_and_scan_response() {
    use fr802x_common::radio::records::{connectable_advertising, connectable_descriptors};
    let addr = [0x01, 2, 3, 4, 5, 0xc4];
    let legacy = connectable_advertising(addr, 14, 0).unwrap();
    assert_eq!(legacy.tx, connectable_descriptors());
    assert_eq!(legacy.control[0x18 / 2], 0xf100);
    let full = connectable_advertising(addr, 31, 31).unwrap();
    assert_eq!(full.tx[0][1], 0x2540);
    assert_eq!(full.tx[1][1], 0x2544);
    assert_eq!(
        full.slot(0x0123_4567)[5],
        legacy.slot(0)[5] + (17 + 31) * 24
    );
    assert!(connectable_advertising(addr, 32, 1).is_none());
    assert!(connectable_advertising(addr, 1, 32).is_none());
}
