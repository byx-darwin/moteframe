//! Checks the build-time identity used on the wire by layout-v2 OTA receivers.
#![cfg(feature = "ota-ab")]

#[path = "../build/ota_identity.rs"]
mod ota_identity;

use ota_identity::{advertisement, device_id, random_address};

const BOARD_A: [u8; 8] = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
const BOARD_B: [u8; 8] = [0x10, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];

#[test]
fn provisioning_requires_a_valid_assigned_device_id() {
    assert_eq!(device_id("0123456789aBcDeF"), Some(BOARD_A));
    for invalid in [
        "",
        "0000000000000000",
        "ffffffffFFFFFFFF",
        "0123456789abcde",
        "0123456789abcde ",
        "0123456789abcdeg",
        "0123456789abcdé",
    ] {
        assert_eq!(device_id(invalid), None, "invalid identity {invalid:?}");
    }
}

#[test]
fn legacy_advertisement_preserves_name_and_carries_the_board_id() {
    let manufacturer = b"\x0b\xff\xff\xff\x01\x23\x45\x67\x89\xab\xcd\xef";
    for (freertos, name) in [(false, b"FR29-XN01"), (true, b"FR29-RTOS")] {
        let data = advertisement(BOARD_A, freertos);
        assert_eq!(&data[..5], b"\x02\x01\x06\x0a\x09");
        assert_eq!(&data[5..14], name);
        assert_eq!(&data[14..], manufacturer);
    }
}

#[test]
fn static_random_address_depends_on_board_manifest_and_profile() {
    let approved = [0x42; 40];
    let bare_slot_a = [0, 0, 0, 0];
    let baseline = random_address(BOARD_A, &approved, bare_slot_a);
    assert_eq!(baseline[5] & 0xc0, 0xc0);
    assert_eq!(random_address(BOARD_A, &approved, bare_slot_a), baseline);
    assert_ne!(random_address(BOARD_B, &approved, bare_slot_a), baseline);
    assert_ne!(random_address(BOARD_A, &[0x63; 40], bare_slot_a), baseline);
    for profile in [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]] {
        assert_ne!(random_address(BOARD_A, &approved, profile), baseline);
    }
}
