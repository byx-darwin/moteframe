//! Provision identity for a layout-v2 OTA maintenance image at build time.

use sha2::{Digest, Sha256};

pub fn device_id(text: &str) -> Option<[u8; 8]> {
    decode_id(text)
}

pub fn decode_id<const LEN: usize>(text: &str) -> Option<[u8; LEN]> {
    if text.len() != LEN * 2 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0; LEN];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    (id != [0; LEN] && id != [0xff; LEN]).then_some(id)
}

pub fn advertisement(id: [u8; 8], freertos: bool) -> [u8; 26] {
    let mut data = *b"\x02\x01\x06\x0a\x09FR29-XN01\x0b\xff\xff\xff\0\0\0\0\0\0\0\0";
    if freertos {
        data[5..14].copy_from_slice(b"FR29-RTOS");
    }
    // The development manufacturer identifier is 0xffff. The board ID is
    // transmitted in the same byte order as its provisioned hex string.
    data[18..].copy_from_slice(&id);
    data
}

pub fn random_address(id: [u8; 8], manifest: &[u8; 40], profile: [u8; 4]) -> [u8; 6] {
    let mut hash = Sha256::new();
    hash.update(b"FR29 layout-v2 maintenance address");
    hash.update(id);
    hash.update(manifest);
    hash.update(profile);
    let digest = hash.finalize();
    let mut address = [0; 6];
    address.copy_from_slice(&digest[..6]);
    address[5] |= 0xc0;
    // The random part of a static-random address cannot be all zeros or ones.
    if address == [0, 0, 0, 0, 0, 0xc0] || address == [0xff; 6] {
        address[0] ^= 1;
    }
    address
}
