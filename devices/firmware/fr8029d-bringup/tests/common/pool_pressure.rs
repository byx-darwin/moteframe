//! Keep the same Host alive across loss of an ACK, exhaustion, and recovery.
use super::{Bench, Central, HOST, Ota, PeerTraffic, pump_until};
use ble_controller::{Controller, HciController, LinkEvent, RandomAddress, Version};
use ble_host_trouble::{HostPacketPool, Resources, host::PacketPool};
use fr8029d_bringup::{
    gatt_runner::{GattIdentity, GattReport},
    ota_roles::{
        InstallState,
        runner::{RequestedRole, RoleControl, run_dual_role},
    },
};
use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::pin,
    task::{Context, Waker},
};

#[test]
fn exhaustion_and_stale_acks_do_not_cross_sessions() {
    let _lease = HOST.lock().unwrap();
    for _ in 0..3 {
        run();
        // All futures and Host resources must have released their leases.
        assert_eq!(available(), HostPacketPool::capacity());
    }
}

fn available() -> usize {
    let packets: Vec<_> = (0..HostPacketPool::capacity())
        .map_while(|_| HostPacketPool::allocate())
        .collect();
    assert!(HostPacketPool::allocate().is_none());
    packets.len()
}

fn start_write(peer: &PeerTraffic, handle: &Cell<u16>, pump: &mut impl FnMut(), round: u8) -> u32 {
    let mut find = vec![0x06, 1, 0, 0xff, 0xff, 0, 0x28];
    find.extend(fr8029d_bringup::gatt::SERVICE_UUID);
    peer.att(&find);
    let (token, group) = peer.reply(pump);
    assert_eq!(group.len(), 5);
    assert_eq!(group[0], 0x07);
    handle.set(u16::from_le_bytes([group[1], group[2]]) + 2);
    peer.send(LinkEvent::Acknowledged(token));
    let cccd = (handle.get() + 1).to_le_bytes();
    peer.att(&[0x0a, cccd[0], cccd[1]]);
    let (read, value) = peer.reply(pump);
    assert_eq!(value, [0x0b, 0, 0], "stale subscription on link {round}");
    peer.send(LinkEvent::Acknowledged(read));
    peer.write_and_ack(pump, cccd, &[1, 0]);
    peer.write(handle.get().to_le_bytes(), &[round; 20]);
    let (token, reply) = peer.reply(pump);
    assert_eq!(reply, [0x13]);
    token
}

fn run() {
    let peer = PeerTraffic::default();
    let advertising = Cell::new(false);
    let scanning = Cell::new(false);
    let version = Version::new(8, 0xffff, 1);
    let bench = Bench {
        advertising: &advertising,
        scanning: &scanning,
        peer: &peer,
    };
    let hci = HciController::new_with_external_wake(Controller::new(bench, version));
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 Model",
        advertising_data: &[2, 1, 6],
    };
    let control = RoleControl::new(RequestedRole::Maintenance);
    let central = Central {
        entries: &Cell::new(0),
        scan_reports: &Cell::new(0),
    };
    let ota = Ota {
        install: Cell::new(InstallState::Idle),
        publish_after_check: Cell::new(false),
    };
    let links = Cell::new(0);
    let handle = Cell::new(0_u16);
    let held = RefCell::new(Vec::new());
    let committed = RefCell::new(Vec::new());
    let mut resources = Resources::new();
    let mut runner = pin!(run_dual_role(
        &hci,
        &mut resources,
        identity,
        &control,
        &central,
        &ota,
        |report| match report {
            GattReport::Connected => links.set(links.get() + 1),
            GattReport::Committed(value) => {
                assert_eq!((value.handle, value.length), (handle.get(), 20));
                committed.borrow_mut().push(value.bytes);
                if links.get() == 2 {
                    // The ATT reply is confirmed. Starve just the notification.
                    held.borrow_mut().extend(
                        (0..HostPacketPool::capacity()).map_while(|_| HostPacketPool::allocate()),
                    );
                    assert_eq!(available(), 0);
                }
            }
            _ => {}
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || {
        let status = runner.as_mut().poll(&mut cx);
        assert!(status.is_pending(), "{status:?}");
    };
    pump_until(&mut pump, || advertising.get());
    let baseline = available();
    assert!(baseline > 0);
    let write = |pump: &mut _, round: u8| {
        pump_until(pump, || advertising.get() && !hci.has_active_connection());
        assert_eq!(available(), baseline, "pool before link {round}");
        peer.connect();
        pump_until(pump, || links.get() == round);
        start_write(&peer, &handle, pump, round)
    };

    let lost = write(&mut pump, 1);
    peer.send(LinkEvent::Disconnected(0x08));
    let live = write(&mut pump, 2);
    assert_ne!(lost, live);
    peer.send(LinkEvent::Acknowledged(lost));
    for _ in 0..16 {
        pump();
    }
    assert!(committed.borrow().is_empty());
    assert!(peer.replies.borrow().is_empty());
    peer.send(LinkEvent::Acknowledged(live));
    pump_until(&mut pump, || {
        advertising.get() && !hci.has_active_connection()
    });
    assert_eq!(*committed.borrow(), [[2; 20]]);
    assert!(!held.borrow().is_empty());
    assert!(peer.replies.borrow().is_empty());
    held.borrow_mut().clear();

    let recovered = write(&mut pump, 3);
    peer.send(LinkEvent::Acknowledged(recovered));
    let (token, echo) = peer.reply(&mut pump);
    assert_eq!(
        echo,
        [&[0x1b][..], &handle.get().to_le_bytes(), &[3; 20]].concat()
    );
    assert_eq!(*committed.borrow(), [[2; 20], [3; 20]]);
    peer.send(LinkEvent::Acknowledged(token));
    peer.send(LinkEvent::Disconnected(0x13));
    pump_until(&mut pump, || {
        advertising.get() && !hci.has_active_connection()
    });
    assert!(peer.replies.borrow().is_empty());
    assert_eq!(available(), baseline);
}
