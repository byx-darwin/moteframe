//! The upstream SMP public-key PDU must fit before ACL fragmentation at 27 bytes.
#![cfg(all(feature = "smp", not(feature = "extended-mtu")))]
use ble_host_trouble::{HostPacketPool, host::PacketPool};

#[test]
fn can_assemble_complete_l2cap_smp_public_key_pdu() {
    let Some(packet) = HostPacketPool::allocate() else {
        panic!("empty host pool")
    };
    assert!(packet.as_ref().len() >= 4 + 1 + 64);
}
