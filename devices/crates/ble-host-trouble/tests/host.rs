//! Real upstream Host and GATT processing against a scripted link peer.
#![allow(clippy::unwrap_used, reason = "Unexpected fixture or protocol failure")]
use ble_controller::FrameKind;
use ble_controller::{
    ConnectionParameters, Controller, HciController, LinkBackend, LinkEvent, LinkFrame, Peer,
    RandomAddress, TxAdmission, Version,
};
use ble_host_trouble::{Resources, build, host::prelude::*};
#[cfg(feature = "central")]
use ble_host_trouble::{
    central_probe::{EchoCheck, GattEchoProfile},
    host::scan::Scanner,
};
#[cfg(feature = "peripheral")]
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
#[cfg(feature = "peripheral")]
use std::cell::Cell;
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

#[cfg(feature = "smp")]
#[test]
fn downstream_can_generate_and_resolve_a_private_address() {
    let key = IdentityResolvingKey::new(1).unwrap();
    let address = BdAddr::new(key.generate_resolvable_address());
    assert!(key.resolve_address(&address));
}

// Default and extended Host pools each have four process-wide slots.
// Keep one complete stack per pool, including cancellation and teardown.
// Bind the lease first so the resources, runner and stack drop before it.
fn host_fixture() -> (std::sync::MutexGuard<'static, ()>, Resources) {
    static POOL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let lease = POOL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (lease, Resources::new())
}

#[derive(Debug, Default)]
struct State {
    #[cfg(feature = "peripheral")]
    advertised: bool,
    #[cfg(feature = "central")]
    initiated: Option<ble_controller::Initiation>,
    #[cfg(feature = "central")]
    scanning: bool,
    events: VecDeque<LinkEvent>,
    sent: Vec<LinkFrame>,
}
#[derive(Clone, Debug, Default)]
struct Backend(Rc<RefCell<State>>);
impl LinkBackend for Backend {
    type Error = ();
    // This offline transport supplies public test input for TrouBLE initialization.
    #[cfg(feature = "smp")]
    fn fill_random(&mut self, bytes: &mut [u8]) -> Result<bool, ()> {
        bytes.fill(0x39);
        Ok(true)
    }
    #[cfg(feature = "smp")]
    fn supports_encryption(&self) -> bool {
        true
    }
    #[cfg(feature = "smp")]
    fn data_length_clock(&self) -> Option<u32> {
        Some(0)
    }
    fn reset(&mut self) -> Result<(), ()> {
        self.0.borrow_mut().events.clear();
        Ok(())
    }
    fn advertise(&mut self, _: &ble_controller::Advertisement) -> Result<(), ()> {
        #[cfg(feature = "peripheral")]
        {
            self.0.borrow_mut().advertised = true;
        }
        Ok(())
    }
    #[cfg(feature = "central")]
    fn initiate(&mut self, request: &ble_controller::Initiation) -> Result<bool, ()> {
        self.0.borrow_mut().initiated = Some(*request);
        Ok(true)
    }
    #[cfg(feature = "central")]
    fn cancel_initiation(&mut self) -> Result<bool, ()> {
        Ok(self.0.borrow_mut().initiated.take().is_some())
    }
    #[cfg(feature = "central")]
    fn start_scan(&mut self, request: &ble_controller::ScanRequest) -> Result<bool, ()> {
        assert!(request.active);
        self.0.borrow_mut().scanning = true;
        Ok(true)
    }
    #[cfg(feature = "central")]
    fn stop_scan(&mut self) -> Result<(), ()> {
        self.0.borrow_mut().scanning = false;
        Ok(())
    }
    fn stop(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        Ok(self.0.borrow_mut().events.pop_front())
    }
    fn transmit(&mut self, t: u32, p: LinkFrame) -> Result<TxAdmission, ()> {
        let mut s = self.0.borrow_mut();
        s.sent.push(p);
        s.events.push_back(LinkEvent::Acknowledged(t));
        Ok(TxAdmission::Committed)
    }
    fn connection_update(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    fn channel_map(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}
fn inject(b: &Backend, att: &[u8]) {
    let mut payload = vec![u8::try_from(att.len()).unwrap(), 0, 4, 0];
    payload.extend_from_slice(att);
    b.0.borrow_mut().events.push_back(LinkEvent::Received(
        LinkFrame::new(FrameKind::Start, &payload).unwrap(),
    ));
}
#[cfg(feature = "peripheral")]
fn count(b: &Backend, opcode: u8) -> usize {
    b.0.borrow()
        .sent
        .iter()
        .filter(|f| f.kind() == FrameKind::Start && f.payload().get(4) == Some(&opcode))
        .count()
}
#[cfg(feature = "peripheral")]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "One ordered real-Host conversation keeps each phase observable"
)]
fn test_should_run_upstream_host_mtu_read_write_subscription_notification_and_disconnect() {
    let b = Backend::default();
    let h = HciController::new(Controller::new(b.clone(), Version::new(0x08, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        h,
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut table: AttributeTable<'_, NoopRawMutex, 12> = AttributeTable::new();
    table
        .add_service(Service::new(0x1800_u16))
        .add_characteristic_ro(0x2a00_u16, b"lab");
    table.add_service(Service::new(0x1801_u16));
    let mut storage = [0; 1];
    let value: Characteristic<u8> = table
        .add_service(Service::new(0xfff0_u16))
        .add_characteristic(
            0xfff1_u16,
            [
                CharacteristicProp::Read,
                CharacteristicProp::Write,
                CharacteristicProp::Notify,
            ],
            0x11,
            &mut storage,
        )
        .build();
    let handle = value.handle.to_le_bytes();
    let cccd = value.cccd_handle.unwrap().to_le_bytes();
    let server =
        AttributeServer::<NoopRawMutex, ble_host_trouble::HostPacketPool, 12, 1>::new(table);
    let mut peripheral = stack.peripheral();
    let mut runner = stack.runner();
    let connected = Cell::new(false);
    let wrote = Cell::new(false);
    let mut run = pin!(runner.run());
    let mut app = pin!(async {
        let acceptor = peripheral
            .advertise(
                &AdvertisementParameters::default(),
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &[2, 1, 6],
                    scan_data: &[],
                },
            )
            .await
            .unwrap();
        let link = acceptor.accept().await.unwrap();
        assert_eq!(link.role(), Role::Peripheral);
        let conn = link.with_attribute_server(&server).unwrap();
        connected.set(true);
        loop {
            match conn.next().await {
                GattConnectionEvent::Gatt { event } => {
                    let is_value = matches!(&event,GattEvent::Write(w) if w.handle()==value.handle);
                    event.accept().unwrap().send().await;
                    if is_value {
                        assert_eq!(conn.get(&value).unwrap(), 0x42);
                        wrote.set(true);
                        value.notify(&conn, &0xa5, false).await.unwrap();
                    }
                }
                GattConnectionEvent::Disconnected { .. } => break,
                _ => {}
            }
        }
    });
    let mut stage = 0;
    let mut completed = false;
    for _ in 0..512 {
        let mut cx = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = run.as_mut().poll(&mut cx) {
            panic!("Host exited: {result:?}");
        }
        if app.as_mut().poll(&mut cx).is_ready() {
            completed = true;
            break;
        }
        match stage {
            0 if b.0.borrow().advertised => {
                b.0.borrow_mut().events.push_back(LinkEvent::Connected(
                    Peer::new([7; 6], true),
                    ConnectionParameters::new(24, 0, 72).unwrap(),
                ));
                stage = 1;
            }
            1 if connected.get() => {
                inject(&b, &[2, 64, 0]);
                stage = 2;
            }
            2 if count(&b, 3) == 1 => {
                inject(&b, &[0x0a, handle[0], handle[1]]);
                stage = 3;
            }
            3 if count(&b, 0x0b) == 1 => {
                inject(&b, &[0x12, cccd[0], cccd[1], 1, 0]);
                stage = 4;
            }
            4 if count(&b, 0x13) == 1 => {
                inject(&b, &[0x12, handle[0], handle[1], 0x42]);
                stage = 5;
            }
            5 if count(&b, 0x13) == 2 && count(&b, 0x1b) == 1 => {
                b.0.borrow_mut()
                    .events
                    .push_back(LinkEvent::Disconnected(0x13));
                stage = 6;
            }
            _ => {}
        }
    }
    assert!(completed, "real Host stalled at script stage {stage}");
    assert!(wrote.get());
    let capture = b.0.borrow();
    let data: Vec<&[u8]> = capture
        .sent
        .iter()
        .filter(|f| f.kind() == FrameKind::Start)
        .map(|f| &f.payload()[4..])
        .collect();
    let mtu = if cfg!(any(feature = "extended-mtu", feature = "smp")) {
        64
    } else {
        23
    };
    assert!(data.contains(&&[3, mtu, 0][..]));
    assert!(data.contains(&&[0x0b, 0x11][..]));
    assert!(data.contains(&&[0x1b, handle[0], handle[1], 0xa5][..]));
}

#[test]
#[cfg(feature = "peripheral")]
fn test_should_propagate_malformed_link_control_through_the_actual_host_runner() {
    let backend = Backend::default();
    let controller =
        HciController::new(Controller::new(backend.clone(), Version::new(6, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        controller,
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut runner = stack.runner();
    let mut peripheral = stack.peripheral();
    let mut run = pin!(runner.run());
    let mut advertise = pin!(async {
        let acceptor = peripheral
            .advertise(
                &AdvertisementParameters::default(),
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &[2, 1, 6],
                    scan_data: &[],
                },
            )
            .await
            .unwrap();
        core::future::pending::<()>().await;
        drop(acceptor);
    });
    let mut injected = false;
    let mut faulted = false;
    for _ in 0..64 {
        let mut cx = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = run.as_mut().poll(&mut cx) {
            assert!(matches!(
                result,
                Err(BleHostError::Controller(
                    ble_controller::HciError::Controller(ble_controller::ControllerError::Protocol)
                ))
            ));
            faulted = true;
            break;
        }
        assert!(advertise.as_mut().poll(&mut cx).is_pending());
        if backend.0.borrow().advertised && !injected {
            let mut state = backend.0.borrow_mut();
            state.events.push_back(LinkEvent::Connected(
                Peer::new([7; 6], true),
                ConnectionParameters::new(24, 0, 72).unwrap(),
            ));
            state.events.push_back(LinkEvent::Received(
                LinkFrame::new(FrameKind::Control, &[0]).unwrap(),
            ));
            injected = true;
        }
    }
    assert!(
        faulted,
        "malformed control did not reach the actual Host error boundary"
    );
}

#[cfg(all(feature = "smp", feature = "peripheral"))]
fn inject_smp(backend: &Backend, command: &[u8]) {
    let mut l2cap = vec![u8::try_from(command.len()).unwrap(), 0, 6, 0];
    l2cap.extend_from_slice(command);
    for (i, part) in l2cap.chunks(27).enumerate() {
        let kind = if i == 0 {
            FrameKind::Start
        } else {
            FrameKind::Continuation
        };
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Received(LinkFrame::new(kind, part).unwrap()));
    }
}

/// A real upstream responder must receive and return the 65-byte SMP public key
/// over the default 27-byte Controller ACL. The link stays clear in this test.
#[cfg(all(feature = "smp", feature = "peripheral"))]
#[test]
fn exchanges_secure_connections_public_keys_over_short_acl_fragments() {
    let backend = Backend::default();
    let hci = HciController::new(Controller::new(backend.clone(), Version::new(8, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        hci,
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut runner = stack.runner();
    let mut peripheral = stack.peripheral();
    let connected = Cell::new(false);
    let mut run = pin!(runner.run());
    let mut app = pin!(async {
        let advertising = peripheral
            .advertise(
                &AdvertisementParameters::default(),
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &[2, 1, 6],
                    scan_data: &[],
                },
            )
            .await
            .unwrap();
        let link = advertising.accept().await.unwrap();
        assert!(!link.security_level().unwrap().encrypted());
        link.request_security().unwrap();
        connected.set(true);
        std::future::pending::<()>().await;
        drop(link);
    });
    let advertised = Cell::new(false);
    let mut requested = false;
    let mut public_sent = false;
    for _ in 0..512 {
        let mut cx = Context::from_waker(Waker::noop());
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert!(app.as_mut().poll(&mut cx).is_pending());
        if backend.0.borrow().advertised && !advertised.replace(true) {
            backend
                .0
                .borrow_mut()
                .events
                .push_back(LinkEvent::Connected(
                    Peer::new([7; 6], true),
                    ConnectionParameters::new(24, 0, 72).unwrap(),
                ));
        }
        let seen = |opcode| {
            backend.0.borrow().sent.iter().any(|f| {
                f.kind() == FrameKind::Start && f.payload().get(2..5) == Some(&[6, 0, opcode])
            })
        };
        if connected.get() && seen(0x0b) && !requested {
            inject_smp(&backend, &[1, 3, 0, 0x08, 16, 0, 0]);
            requested = true;
        }
        if requested && !public_sent && seen(2) {
            // SEC 2 P-256 generator in SMP (little-endian) coordinate order.
            let mut key = vec![0x0c];
            for coord in [
                "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
                "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
            ] {
                for i in (0..32).rev() {
                    key.push(u8::from_str_radix(&coord[2 * i..2 * i + 2], 16).unwrap());
                }
            }
            inject_smp(&backend, &key);
            public_sent = true;
        }
        if public_sent && seen(0x0c) {
            let s = backend.0.borrow();
            let start = s
                .sent
                .iter()
                .position(|f| {
                    f.kind() == FrameKind::Start && f.payload().get(2..5) == Some(&[6, 0, 12])
                })
                .unwrap();
            if let Some(tail) = s.sent.get(start + 1..start + 3) {
                assert!(tail.iter().all(|p| p.kind() == FrameKind::Continuation));
                assert_eq!(
                    s.sent[start..start + 3]
                        .iter()
                        .map(|p| p.payload().len())
                        .sum::<usize>(),
                    69
                );
                return;
            }
        }
    }
    panic!("upstream pairing did not return a fragmented public key");
}

#[cfg(feature = "smp")]
#[test]
fn holds_nonbonded_ltk_until_the_controller_can_request_it() {
    let controller = HciController::new(Controller::new(
        Backend::default(),
        Version::new(8, 0xffff, 1),
    ));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        controller,
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let ephemeral = BondInformation::new(
        Identity::from(Address::random([7; 6])),
        LongTermKey::new(1),
        SecurityLevel::Encrypted,
        false,
    );
    assert!(stack.add_bond_information(ephemeral).is_ok());
}

#[cfg(feature = "central")]
#[derive(Default)]
struct Selected(core::cell::Cell<bool>);

#[cfg(feature = "central")]
const FIXTURE_SERVICE: [u8; 16] = 0x2f80_29d2_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
#[cfg(feature = "central")]
const FIXTURE_VALUE: [u8; 16] = 0x2f80_29d3_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();

#[cfg(feature = "central")]
impl EventHandler for Selected {
    fn on_adv_reports(&self, reports: ble_host_trouble::host::scan::LeAdvReportsIter<'_>) {
        for report in reports {
            let report = report.unwrap();
            if report.addr == BdAddr::new([7; 6])
                && report.data.strip_prefix(&[17, 7]) == Some(&FIXTURE_SERVICE[..])
            {
                self.0.set(true);
            }
        }
    }
}

#[cfg(feature = "central")]
fn fixture_scan_report() -> LinkEvent {
    let mut advertised = [0; 18];
    advertised[..2].copy_from_slice(&[17, 7]);
    advertised[2..].copy_from_slice(&FIXTURE_SERVICE);
    LinkEvent::AdvertisingReport(
        ble_controller::ScanReport::new(
            ble_controller::LeAdvEventKind::AdvInd,
            Peer::new([7; 6], true),
            ble_controller::AdvertisingData::new(&advertised).unwrap(),
            -50,
        )
        .unwrap(),
    )
}

#[cfg(all(feature = "central", feature = "peripheral"))]
#[test]
fn upstream_role_handoff_releases_the_only_host_slot_after_a_late_initiation() {
    let backend = Backend::default();
    let hci = HciController::new(Controller::new(backend.clone(), Version::new(8, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        hci.borrowed(),
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut central = stack.central();
    let mut runner = stack.runner();
    let mut run = pin!(runner.run());
    let mut cx = Context::from_waker(Waker::noop());
    let peers = [Address::random([7; 6])];
    let config = ConnectConfig {
        scan_config: ScanConfig {
            filter_accept_list: &peers,
            ..Default::default()
        },
        connect_params: RequestedConnParams::default(),
    };
    let mut connect = Box::pin(central.connect(&config));
    for _ in 0..16 {
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert!(connect.as_mut().poll(&mut cx).is_pending());
        if backend.0.borrow().initiated.is_some() {
            break;
        }
    }
    let request = backend.0.borrow_mut().initiated.take().unwrap();
    // Hardware won the race. Trouble's cancel reaches HCI when there is no
    // initiation left to cancel, but the abandoned success still reaches Rx.
    backend
        .0
        .borrow_mut()
        .events
        .push_back(LinkEvent::CentralConnected(
            request.peer,
            request.parameters,
        ));
    drop(connect);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(stack.connections().next().is_none());
    assert!(!hci.radio_quiet().unwrap());
    hci.retire_link_for_handoff(ble_controller::ConnectionRole::Central)
        .unwrap();
    assert!(
        !hci.radio_quiet().unwrap(),
        "Host still needs its disconnect"
    );
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(hci.radio_quiet().unwrap());

    let peripheral_peer = Address::random([9; 6]);
    let mut peripheral = stack.peripheral();
    let mut accept = pin!(async {
        peripheral
            .advertise(
                &AdvertisementParameters::default(),
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &[2, 1, 6],
                    scan_data: &[],
                },
            )
            .await
            .unwrap()
            .accept()
            .await
            .unwrap()
    });
    assert!(accept.as_mut().poll(&mut cx).is_pending());
    assert!(backend.0.borrow().advertised);
    backend
        .0
        .borrow_mut()
        .events
        .push_back(LinkEvent::Connected(
            Peer::new([9; 6], true),
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
    assert!(run.as_mut().poll(&mut cx).is_pending());
    let Poll::Ready(connection) = accept.as_mut().poll(&mut cx) else {
        panic!("the only Host connection slot was not released");
    };
    assert_eq!(connection.role(), Role::Peripheral);
    assert_eq!(connection.peer_address(), peripheral_peer);
}

#[cfg(all(feature = "central", feature = "peripheral"))]
#[test]
fn upstream_role_handoff_releases_a_late_peripheral_before_central_can_connect_again() {
    let backend = Backend::default();
    let hci = HciController::new(Controller::new(backend.clone(), Version::new(8, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        hci.borrowed(),
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut runner = stack.runner();
    let mut run = pin!(runner.run());
    let mut cx = Context::from_waker(Waker::noop());
    let mut peripheral = stack.peripheral();
    let mut accept = Box::pin(async {
        peripheral
            .advertise(
                &AdvertisementParameters::default(),
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &[2, 1, 6],
                    scan_data: &[],
                },
            )
            .await
            .unwrap()
            .accept()
            .await
            .unwrap()
    });
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(accept.as_mut().poll(&mut cx).is_pending());
    assert!(backend.0.borrow().advertised);
    backend
        .0
        .borrow_mut()
        .events
        .push_back(LinkEvent::Connected(
            Peer::new([9; 6], true),
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
    hci.service().unwrap();
    drop(accept);
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(stack.connections().next().is_none());
    assert!(!hci.radio_quiet().unwrap());
    hci.retire_link_for_handoff(ble_controller::ConnectionRole::Peripheral)
        .unwrap();
    assert!(run.as_mut().poll(&mut cx).is_pending());
    assert!(hci.radio_quiet().unwrap());

    let mut central = stack.central();
    let peers = [Address::random([7; 6])];
    let config = ConnectConfig {
        scan_config: ScanConfig {
            filter_accept_list: &peers,
            ..Default::default()
        },
        connect_params: RequestedConnParams::default(),
    };
    let mut connect = pin!(central.connect(&config));
    assert!(connect.as_mut().poll(&mut cx).is_pending());
    let request = backend.0.borrow_mut().initiated.take().unwrap();
    backend
        .0
        .borrow_mut()
        .events
        .push_back(LinkEvent::CentralConnected(
            request.peer,
            request.parameters,
        ));
    assert!(run.as_mut().poll(&mut cx).is_pending());
    let Poll::Ready(Ok(connection)) = connect.as_mut().poll(&mut cx) else {
        panic!("the only Host connection slot was not released");
    };
    assert_eq!(connection.role(), Role::Central);
    assert_eq!(connection.peer_address(), peers[0]);
}

#[cfg(feature = "central")]
#[test]
fn parallel_central_trials_keep_the_full_packet_pool_for_each_peer() {
    let start = std::sync::RwLock::new(());
    std::thread::scope(|scope| {
        // Release all readers together, including on a partial spawn failure.
        let _gate = start.write().unwrap();
        for i in 0..8 {
            let start = &start;
            scope.spawn(move || {
                drop(start.read().unwrap());
                if i % 2 == 0 {
                    replay_echo_read(b"\x0bFR29READ", true);
                } else {
                    replay_echo_read(b"\x0bFR29REAE", false);
                }
            });
        }
    });
}

#[cfg(feature = "central")]
#[test]
fn upstream_central_scans_reconnects_and_receives_notifications_from_the_current_handles() {
    replay_echo_read(b"\x0bFR29READ", true);
}

#[cfg(feature = "central")]
#[test]
fn upstream_central_rejects_invalid_reads_before_enabling_notifications() {
    for response in [
        &b"\x0bFR29REAE"[..],
        b"\x0bFR29REA",
        b"\x0bFR29READ!",
        b"\x01\x0a\x16\x00\x02", // Read Not Permitted on the new handle
    ] {
        replay_echo_read(response, false);
    }
}

#[cfg(feature = "central")]
fn replay_echo_read(second_response: &[u8], success: bool) {
    let echo = GattEchoProfile::new(FIXTURE_SERVICE, FIXTURE_VALUE);
    let backend = Backend::default();
    let hci = HciController::new(Controller::new(backend.clone(), Version::new(8, 0xffff, 1)));
    let (_pool, mut resources) = host_fixture();
    let stack = build(
        hci,
        &mut resources,
        RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
    );
    let mut central = stack.central();
    let mut runner = stack.runner();
    let selected = Selected::default();
    let mut run = pin!(runner.run_with_handler(&selected));
    let peers = [ble_host_trouble::host::Address::random([7; 6])];
    let config = ConnectConfig {
        scan_config: ScanConfig {
            filter_accept_list: &peers,
            ..Default::default()
        },
        connect_params: RequestedConnParams::default(),
    };
    let mut trial = pin!(async {
        for (check, sequence) in [(EchoCheck::FirstFragment, 11), (EchoCheck::Complete, 71)] {
            selected.0.set(false);
            let mut scanner = Scanner::new(&mut central);
            let session = scanner.scan(&ScanConfig::default()).await.unwrap();
            core::future::poll_fn(|_| {
                if selected.0.get() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            session.stop().await;
            let link = central.connect(&config).await.unwrap();
            assert_eq!(link.role(), Role::Central);
            assert_eq!(link.peer_address(), peers[0]);
            let result = echo.exchange_with(&stack, &link, sequence, check).await;
            if check == EchoCheck::FirstFragment || success {
                result.unwrap();
            } else if second_response[0] == 1 {
                assert!(matches!(result, Err(BleHostError::BleHost(Error::Att(_)))));
            } else {
                assert!(matches!(
                    result,
                    Err(BleHostError::BleHost(Error::InvalidValue))
                ));
            }
            assert_eq!(link.att_mtu(), 23);
            link.disconnect();
            assert!(matches!(
                link.next().await,
                ConnectionEvent::Disconnected { .. }
            ));
        }
    });
    drive_echo_peer(&backend, second_response, success, |cx| {
        assert!(run.as_mut().poll(cx).is_pending());
        trial.as_mut().poll(cx).is_ready()
    });
}

#[cfg(feature = "central")]
fn drive_echo_peer(
    backend: &Backend,
    second_response: &[u8],
    success: bool,
    mut complete: impl FnMut(&mut Context<'_>) -> bool,
) {
    let mut advertised = false;
    let mut attempts = 0;
    let mut sent = 0;
    let mut reads = Vec::new();
    let mut subscribed = false;
    let mut deferred_notification: Option<Vec<u8>> = None;
    for _ in 0..256 {
        let mut cx = Context::from_waker(Waker::noop());
        if complete(&mut cx) {
            assert_eq!(attempts, 2);
            let writes = fixture_fragment_writes(backend);
            assert_eq!(reads, [12, 22]);
            assert_eq!(subscribed, success);
            if success {
                assert_eq!(writes, [(12, 0xa2, 11), (22, 0xa1, 71)]);
            } else {
                assert_eq!(writes, [(12, 0xa2, 11)]);
            }
            return;
        }
        let mut radio = backend.0.borrow_mut();
        if radio.scanning && !advertised {
            radio.events.push_back(fixture_scan_report());
            advertised = true;
        }
        if let Some(request) = radio.initiated.take() {
            attempts += 1;
            advertised = false;
            subscribed = false;
            assert!(!radio.scanning, "scan still active during initiation");
            assert_eq!(request.peer, Peer::new([7; 6], true));
            radio.events.push_back(LinkEvent::CentralConnected(
                Peer::new([7; 6], true),
                ConnectionParameters::new(64, 0, 800).unwrap(),
            ));
        }
        let new_frames = radio.sent[sent..].to_vec();
        sent = radio.sent.len();
        drop(radio);
        if let Some(notification) = deferred_notification.take() {
            inject(backend, &notification);
        }
        for frame in new_frames {
            if frame.kind() == FrameKind::Start {
                if let [0x0a, handle, 0] = &frame.payload()[4..] {
                    assert!(!subscribed);
                    assert_eq!(*handle, attempts * 10 + 2);
                    reads.push(*handle);
                    inject(
                        backend,
                        if attempts == 1 {
                            b"\x0bFR29READ"
                        } else {
                            second_response
                        },
                    );
                    continue;
                }
                deferred_notification = fixture_att_response(
                    backend,
                    attempts * 10,
                    &frame.payload()[4..],
                    &mut subscribed,
                );
            }
        }
    }
    panic!(
        "the central trial did not complete after {attempts} attempts; opcodes {:02x?}",
        fixture_opcodes(backend)
    );
}

#[cfg(feature = "central")]
fn fixture_fragment_writes(backend: &Backend) -> Vec<(u8, u8, u8)> {
    backend
        .0
        .borrow()
        .sent
        .iter()
        .filter(|frame| frame.kind() == FrameKind::Start)
        .filter_map(|frame| match &frame.payload()[4..] {
            [0x12, handle, 0, command @ (0xa1 | 0xa2), seq] => Some((*handle, *command, *seq)),
            _ => None,
        })
        .collect()
}

#[cfg(feature = "central")]
fn fixture_opcodes(backend: &Backend) -> Vec<u8> {
    backend
        .0
        .borrow()
        .sent
        .iter()
        .map(|frame| match frame.kind() {
            FrameKind::Start => frame.payload()[4],
            _ => frame.payload()[0],
        })
        .collect()
}

#[cfg(feature = "central")]
fn fixture_att_response(
    backend: &Backend,
    base: u8,
    request: &[u8],
    subscribed: &mut bool,
) -> Option<Vec<u8>> {
    let end = base + 3;
    let value = base + 2;
    let error = [1, request[0], request[1], request[2], 0x0a];
    match request {
        [0x02, low, high] if u16::from_le_bytes([*low, *high]) >= 23 => {
            inject(backend, &[3, 23, 0]);
        }
        [0x06, 1, 0, 0xff, 0xff, 0, 0x28, uuid @ ..] if uuid == FIXTURE_SERVICE => {
            inject(backend, &[7, base, 0, end, 0]);
        }
        [0x08, start, 0, last, 0, 3, 0x28] if *start == base && *last == end => {
            let mut declaration = [0; 23];
            declaration[..7].copy_from_slice(&[9, 21, base + 1, 0, 0x1a, value, 0]);
            declaration[7..].copy_from_slice(&FIXTURE_VALUE);
            inject(backend, &declaration);
        }
        [0x06 | 0x08, ..] => inject(backend, &error),
        [0x04, start, 0, last, 0] if *start == end && *last == end => {
            inject(backend, &[5, 1, end, 0, 2, 0x29]);
        }
        [0x12, handle, 0, 1, 0] if *handle == end => {
            *subscribed = true;
            inject(backend, &[0x13]);
        }
        [0x12, handle, 0, trigger @ (0xa1 | 0xa2), sequence] if *handle == value => {
            assert!(
                *subscribed,
                "notify used before subscribing the current CCCD"
            );
            inject(backend, &[0x13]);
            let mut notification = vec![0x1b, value, 0];
            notification.extend(*sequence..*sequence + 20);
            inject(backend, &notification);
            if *trigger == 0xa1 {
                notification.truncate(3);
                notification.extend(*sequence + 20..*sequence + 27);
                // The compact profile has only two ACL receive slots.
                // Central-only and dual-role test all three ATT messages,
                // including the write response, in one burst.
                #[cfg(feature = "compact-peripheral")]
                return Some(notification);
                #[cfg(not(feature = "compact-peripheral"))]
                inject(backend, &notification);
            }
        }
        [0x12, handle, 0, data @ ..] if *handle == value && data.len() == 20 => {
            assert!(*subscribed, "echo used before subscribing the current CCCD");
            inject(backend, &[0x13]);
            let mut notification = vec![0x1b, value, 0];
            notification.extend_from_slice(data);
            inject(backend, &notification);
        }
        _ => panic!("unexpected ATT request {request:02x?} for service {base}"),
    }
    None
}
