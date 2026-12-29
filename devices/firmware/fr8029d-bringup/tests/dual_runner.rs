//! Run both roles through the same firmware Host and scripted radio.
#![cfg(feature = "ble-dual-role-runner")]
#![allow(clippy::unwrap_used)]
#![allow(
    clippy::mut_mut,
    reason = "The shared model implements the OTA and journal traits on its mutable borrow"
)]

use ble_controller::{
    Advertisement, ConnectionParameters, Controller, FrameKind, HciController, HciControllerRef,
    Initiation, LinkBackend, LinkEvent, LinkFrame, Peer, RandomAddress, ScanRequest, TxAdmission,
    Version,
};
use ble_host_trouble::{
    HostPacketPool, Resources,
    host::{prelude::*, scan::Scanner},
};
use fr8029d_bringup::{
    boot_journal,
    boot_policy::{BootAction, Slot},
    flash_layout::{CONFIG_A, CONFIG_B, FLASH_ENV},
    gatt_runner::{GattIdentity, GattReport, GattRunError, OtaReply},
    ota::{Error, manifest},
    ota_roles::{
        ExitCheck, InstallState, Phase,
        ab::{AbMaintenance, AbMedium, MaintenancePolicy},
        runner::{CentralApplication, MaintenanceOta, RequestedRole, RoleControl, run_dual_role},
    },
};
use moteframe_ota::MaintenanceStatus;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    convert::Infallible,
    future::Future,
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

#[path = "common/ota_ab_medium.rs"]
mod medium;
use medium::{Nor, descriptor, image};

// TrouBLE's default host pool is process-global.
static HOST: Mutex<()> = Mutex::new(());

#[derive(Debug, Default)]
struct PeerTraffic {
    events: RefCell<VecDeque<LinkEvent>>,
    replies: RefCell<VecDeque<(u32, Vec<u8>)>>,
    initiated: Cell<Option<(Peer, ConnectionParameters)>>,
}

impl PeerTraffic {
    fn send(&self, event: LinkEvent) {
        self.events.borrow_mut().push_back(event);
    }

    fn advertise(&self, kind: ble_controller::LeAdvEventKind, address: Peer, data: &[u8]) {
        self.send(LinkEvent::AdvertisingReport(
            ble_controller::ScanReport::new(
                kind,
                address,
                ble_controller::AdvertisingData::new(data).unwrap(),
                -50,
            )
            .unwrap(),
        ));
    }

    fn connect(&self) {
        self.send(LinkEvent::Connected(
            Peer::new([7; 6], true),
            ConnectionParameters::new(60, 0, 200).unwrap(),
        ));
    }

    fn att(&self, packet: &[u8]) {
        let mut bytes = vec![u8::try_from(packet.len()).unwrap(), 0, 4, 0];
        bytes.extend(packet);
        self.send(LinkEvent::Received(
            LinkFrame::new(FrameKind::Start, &bytes).unwrap(),
        ));
    }

    fn write(&self, handle: [u8; 2], payload: &[u8]) {
        let mut packet = vec![0x12, handle[0], handle[1]];
        packet.extend(payload);
        self.att(&packet);
    }

    fn reply(&self, pump: &mut impl FnMut()) -> (u32, Vec<u8>) {
        pump_until(pump, || !self.replies.borrow().is_empty());
        self.replies.borrow_mut().pop_front().unwrap()
    }

    fn write_and_ack(&self, pump: &mut impl FnMut(), handle: [u8; 2], payload: &[u8]) {
        self.write(handle, payload);
        let (token, reply) = self.reply(pump);
        assert_eq!(reply, [0x13]);
        self.send(LinkEvent::Acknowledged(token));
        pump();
    }
}

fn pump_until(pump: &mut impl FnMut(), condition: impl Fn() -> bool) {
    for _ in 0..128 {
        pump();
        if condition() {
            return;
        }
    }
    panic!("Host did not reach the expected state");
}

#[derive(Debug)]
struct Bench<'a> {
    advertising: &'a Cell<bool>,
    scanning: &'a Cell<bool>,
    peer: &'a PeerTraffic,
}

impl LinkBackend for Bench<'_> {
    type Error = ();
    #[cfg(feature = "ble-gatt-dle")]
    fn supports_data_length(&self) -> bool {
        true
    }
    #[cfg(feature = "ble-gatt-dle")]
    fn data_length_clock(&self) -> Option<u32> {
        Some(0)
    }
    fn reset(&mut self) -> Result<(), ()> {
        self.stop()
    }
    fn advertise(&mut self, _: &Advertisement) -> Result<(), ()> {
        assert!(!self.scanning.get());
        self.advertising.set(true);
        Ok(())
    }
    fn stop(&mut self) -> Result<(), ()> {
        self.advertising.set(false);
        self.scanning.set(false);
        Ok(())
    }
    fn start_scan(&mut self, _: &ScanRequest) -> Result<bool, ()> {
        assert!(!self.advertising.get());
        self.scanning.set(true);
        Ok(true)
    }
    fn stop_scan(&mut self) -> Result<(), ()> {
        self.scanning.set(false);
        Ok(())
    }
    fn initiate(&mut self, request: &Initiation) -> Result<bool, ()> {
        assert!(!self.scanning.get());
        self.peer
            .initiated
            .set(Some((request.peer, request.parameters)));
        Ok(true)
    }
    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        Ok(self.peer.events.borrow_mut().pop_front())
    }
    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, ()> {
        let payload = frame.payload();
        if frame.kind() == FrameKind::Start && payload.get(2..4) == Some(&[4, 0]) {
            self.peer
                .replies
                .borrow_mut()
                .push_back((token, payload[4..].into()));
        } else {
            self.peer.send(LinkEvent::Acknowledged(token));
        }
        #[cfg(feature = "ble-gatt-dle")]
        if frame.kind() == FrameKind::Control && payload[0] == 0x14 {
            let response =
                LinkFrame::new(FrameKind::Control, &[0x15, 251, 0, 72, 8, 251, 0, 72, 8]).unwrap();
            self.peer.send(LinkEvent::Received(response));
        }
        Ok(TxAdmission::Committed)
    }
    fn connection_update(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    fn channel_map(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}

struct Central<'a> {
    entries: &'a Cell<usize>,
    scan_reports: &'a Cell<usize>,
}

impl EventHandler for Central<'_> {
    fn on_adv_reports(&self, reports: ble_host_trouble::host::scan::LeAdvReportsIter<'_>) {
        self.scan_reports
            .set(self.scan_reports.get() + reports.flatten().count());
    }
}

impl CentralApplication<Bench<'_>> for Central<'_> {
    async fn run(
        &self,
        stack: &Stack<'_, HciControllerRef<'_, Bench<'_>>, HostPacketPool>,
    ) -> Result<Infallible, GattRunError<()>> {
        self.entries.set(self.entries.get() + 1);
        let mut central = stack.central();
        let mut scanner = Scanner::new(&mut central);
        let _scan = scanner
            .scan(&ScanConfig::default())
            .await
            .map_err(GattRunError::Host)?;
        core::future::pending().await
    }
}

struct Ota {
    install: Cell<InstallState>,
    publish_after_check: Cell<bool>,
}

impl MaintenanceOta for Ota {
    fn poll_request(
        &self,
        request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>,
    ) -> Poll<OtaReply> {
        assert!(
            request.is_none(),
            "no peer submitted an authorized write in this fixture"
        );
        Poll::Ready(OtaReply::Rejected)
    }

    fn poll_exit_check(&self, _: &mut Context<'_>) -> Poll<ExitCheck> {
        let install = self.install.get();
        if self.publish_after_check.replace(false) {
            self.install.set(InstallState::TrialPending);
        }
        Poll::Ready(ExitCheck {
            receiver: MaintenanceStatus::Idle,
            install,
            att_reply_pending: false,
        })
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercise the complete role lifecycle with one Host"
)]
fn the_same_runner_restarts_central_only_after_maintenance_can_exit() {
    let _guard = HOST.lock().unwrap();
    let control = RoleControl::new(RequestedRole::Central);
    let advertising = Cell::new(false);
    let scanning = Cell::new(false);
    let central_entries = Cell::new(0);
    let ota = Ota {
        install: Cell::new(InstallState::TrialPending),
        publish_after_check: Cell::new(false),
    };
    let scan_reports = Cell::new(0);
    let central = Central {
        entries: &central_entries,
        scan_reports: &scan_reports,
    };
    let mut resources = Resources::new();
    let version = Version::new(8, 0xffff, 1);
    let peer = PeerTraffic::default();
    let hci = HciController::new_with_external_wake(Controller::new(
        Bench {
            advertising: &advertising,
            scanning: &scanning,
            peer: &peer,
        },
        version,
    ));
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 Model",
        advertising_data: &[2, 1, 6],
    };
    let mut run = pin!(run_dual_role(
        &hci,
        &mut resources,
        identity,
        &control,
        &central,
        &ota,
        |_| {}
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || {
        let status = run.as_mut().poll(&mut cx);
        assert!(status.is_pending(), "{status:?}");
    };
    // A requested default Central role must still check the boot record.
    for _ in 0..16 {
        pump();
    }
    assert_eq!(control.phase(), Phase::Maintenance);
    assert!(advertising.get());
    assert!(!scanning.get());
    assert_eq!(central_entries.get(), 0);
    ota.install.set(InstallState::Idle);
    control.request(RequestedRole::Central);
    for _ in 0..16 {
        pump();
    }
    assert_eq!(central_entries.get(), 1);
    assert!(scanning.get());
    peer.advertise(
        ble_controller::LeAdvEventKind::AdvInd,
        Peer::new([7; 6], true),
        &[2, 1, 6],
    );
    for _ in 0..16 {
        pump();
    }
    assert_eq!(
        scan_reports.get(),
        1,
        "the app must see the HCI advertising report"
    );
    control.request(RequestedRole::Maintenance);
    for _ in 0..64 {
        pump();
    }
    assert_eq!(control.phase(), Phase::Maintenance);
    assert!(advertising.get());
    assert!(!scanning.get());
    ota.install.set(InstallState::TrialPending);
    control.request(RequestedRole::Central);
    for _ in 0..16 {
        pump();
    }
    assert_eq!(central_entries.get(), 1);
    assert!(advertising.get());
    // If the journal changes after initial approval, re-open the advertiser
    // and never start Central using the old readback.
    ota.install.set(InstallState::Idle);
    ota.publish_after_check.set(true);
    control.request(RequestedRole::Central);
    for _ in 0..64 {
        pump();
    }
    assert_eq!(control.phase(), Phase::Maintenance);
    assert_eq!(central_entries.get(), 1);
    assert!(advertising.get());

    ota.install.set(InstallState::Idle);
    control.request(RequestedRole::Central);
    for _ in 0..64 {
        pump();
    }
    assert_eq!(control.phase(), Phase::Central);
    assert!(!advertising.get());
    assert!(scanning.get());
    assert_eq!(central_entries.get(), 2);
}

impl AbMedium for &mut Nor {
    fn check_idle_protection(&mut self) -> Result<(), Error> {
        if self.idle_protected {
            Ok(())
        } else {
            Err(Error::Media)
        }
    }
}

struct Policy {
    authorized: Cell<bool>,
    window: Cell<Poll<bool>>,
}

impl MaintenancePolicy for Policy {
    fn may_write(&self, connection: &Connection<'_, HostPacketPool>, _: &[u8]) -> bool {
        assert!(connection.is_connected());
        self.authorized.get()
    }

    fn poll_flash_window(&self, _: u32, _: &mut Context<'_>) -> Poll<bool> {
        self.window.get()
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "The wire transcript keeps the two links and FINISH replay together"
)]
fn actual_slot_receiver_resumes_and_blocks_central_until_reboot() {
    let _guard = HOST.lock().unwrap();
    let running = Slot::A;
    let target = Slot::B;
    let prior = image(running, 0xa5, 512);
    let candidate = image(target, 0x1e, 4600);
    let trusted = manifest(&candidate).unwrap();
    let mut nor = Nor::new(running, target, &prior);
    let before = nor.bytes.clone();
    let storage = RefCell::new(&mut nor);
    let policy = Policy {
        authorized: Cell::new(false),
        window: Cell::new(Poll::Ready(true)),
    };
    let ota = AbMaintenance::new(&storage, running, trusted, &policy);
    let control = RoleControl::new(RequestedRole::Maintenance);
    let advertising = Cell::new(false);
    let scanning = Cell::new(false);
    let starts = Cell::new(0);
    let links = Cell::new(0);
    let peer = PeerTraffic::default();
    let scan_reports = Cell::new(0);
    let central = Central {
        entries: &starts,
        scan_reports: &scan_reports,
    };
    let mut resources = Resources::new();
    let version = Version::new(8, 0xffff, 1);
    let hci = HciController::new_with_external_wake(Controller::new(
        Bench {
            advertising: &advertising,
            scanning: &scanning,
            peer: &peer,
        },
        version,
    ));
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 Model",
        advertising_data: &[2, 1, 6],
    };
    let mut run = pin!(run_dual_role(
        &hci,
        &mut resources,
        identity,
        &control,
        &central,
        &ota,
        |event| {
            if event == GattReport::Connected {
                links.set(links.get() + 1);
            }
        },
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || assert!(run.as_mut().poll(&mut cx).is_pending());
    pump_until(&mut pump, || advertising.get());
    peer.connect();
    pump_until(&mut pump, || links.get() == 1);

    let mut find = vec![0x06, 1, 0, 0xff, 0xff, 0, 0x28];
    find.extend(0x2f8029e0_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes());
    peer.att(&find);
    let (token, group) = peer.reply(&mut pump);
    assert_eq!(group[0], 0x07);
    let [lo, hi] = (u16::from_le_bytes([group[1], group[2]]) + 2).to_le_bytes();
    peer.send(LinkEvent::Acknowledged(token));
    let handle = [lo, hi];
    let begin = [&[1][..], &trusted[..8]].concat();

    peer.write(handle, &begin);
    let (denied, reply) = peer.reply(&mut pump);
    assert_eq!(reply, [0x01, 0x12, lo, hi, 0x13]);
    assert_eq!(storage.borrow().bytes, before);
    peer.send(LinkEvent::Acknowledged(denied));

    policy.authorized.set(true);
    // Model a concurrent writer retaining the same NOR lease. Exercise the
    // actual GATT/SharedMedium path, with authorization and timing allowed.
    {
        let busy = storage.borrow_mut();
        let counts = (busy.erases.len(), busy.writes);
        peer.write(handle, &begin);
        let (blocked, reply) = peer.reply(&mut pump);
        assert_eq!(reply, [0x01, 0x12, lo, hi, 0x13]);
        peer.send(LinkEvent::Acknowledged(blocked));
        pump();
        assert_eq!((busy.erases.len(), busy.writes), counts);
        assert_eq!(busy.bytes, before);
    }
    policy.window.set(Poll::Pending);
    peer.write(handle, &begin);
    for _ in 0..16 {
        pump();
    }
    assert!(peer.replies.borrow().is_empty());
    assert_eq!(storage.borrow().bytes, before);
    policy.window.set(Poll::Ready(true));
    let (begin_token, reply) = peer.reply(&mut pump);
    assert_eq!(reply, [0x13]);
    peer.send(LinkEvent::Acknowledged(begin_token));

    let send = |pump: &mut _, from: usize, to: usize| {
        for (index, data) in candidate[from..to].chunks(15).enumerate() {
            let offset = u32::try_from(from + 15 * index).unwrap().to_le_bytes();
            peer.write_and_ack(pump, handle, &[&[2], &offset[..], data].concat());
        }
    };
    send(&mut pump, 0, 4400);
    peer.send(LinkEvent::Disconnected(0x08));
    pump_until(&mut pump, || {
        advertising.get() && !hci.has_active_connection()
    });
    control.request(RequestedRole::Central);
    for _ in 0..16 {
        pump();
    }
    assert_eq!(control.phase(), Phase::Maintenance);
    peer.connect();
    pump_until(&mut pump, || links.get() == 2);
    let resume = [&[4][..], &trusted[..8], &4096_u32.to_le_bytes()].concat();
    peer.write_and_ack(&mut pump, handle, &resume);
    send(&mut pump, 4096, candidate.len());
    peer.write(handle, &[3]);
    let (_, finished) = peer.reply(&mut pump);
    assert_eq!(finished, [0x13]);
    peer.send(LinkEvent::Disconnected(0x08)); // FINISH response is lost over the air.
    pump_until(&mut pump, || {
        advertising.get() && !hci.has_active_connection()
    });
    peer.connect();
    pump_until(&mut pump, || links.get() == 3);
    let before_replay = storage.borrow().writes;
    peer.write_and_ack(&mut pump, handle, &[3]);
    assert_eq!(before_replay, storage.borrow().writes);
    assert!(!ota.abort_suspended());
    assert_eq!(control.phase(), Phase::Maintenance);
    assert!(!scanning.get());
    assert_eq!(starts.get(), 0);

    let mut nor = storage.borrow_mut();
    let published = boot_journal::load(&mut *nor).unwrap().unwrap();
    assert!(matches!(published.state.boot_action(),
        BootAction::PersistAttempt { trial, .. } if trial.slot() == target));
    let base = target.physical_range().start as usize;
    assert_eq!(nor.bytes[base..base + candidate.len()], candidate);
    for region in [FLASH_ENV, CONFIG_A, CONFIG_B] {
        let range = region.start as usize..region.end as usize;
        assert_eq!(nor.bytes[range.clone()], before[range]);
    }
}

#[test]
fn a_fresh_receiver_requires_idle_nor_and_the_durable_boot_record() {
    let running = Slot::A;
    let target = Slot::B;
    let prior = image(running, 0xa5, 512);
    let candidate = image(target, 0x1e, 512);
    let trusted = manifest(&candidate).unwrap();
    let mut nor = Nor::new(running, target, &prior);
    let storage = RefCell::new(&mut nor);
    let policy = Policy {
        authorized: Cell::new(false),
        window: Cell::new(Poll::Ready(true)),
    };
    let report = |policy: &Policy| {
        let ota = AbMaintenance::new(&storage, running, trusted, policy);
        assert!(!ota.abort_suspended());
        ota.poll_exit_check(&mut Context::from_waker(Waker::noop()))
    };
    let check = |install| {
        Poll::Ready(ExitCheck {
            receiver: MaintenanceStatus::Idle,
            install,
            att_reply_pending: false,
        })
    };
    assert_eq!(report(&policy), check(InstallState::Idle));
    storage.borrow_mut().idle_protected = false;
    assert_eq!(report(&policy), check(InstallState::Uncertain));
    storage.borrow_mut().idle_protected = true;
    policy.window.set(Poll::Pending);
    assert_eq!(report(&policy), Poll::Pending);
    policy.window.set(Poll::Ready(true));
    {
        let mut access = storage.borrow_mut();
        let record = boot_journal::load(&mut *access).unwrap().unwrap();
        let staged = record.state.stage(descriptor(target, &candidate)).unwrap();
        boot_journal::append(&mut *access, Some(record), staged).unwrap();
    }
    assert_eq!(report(&policy), check(InstallState::TrialPending));
}

#[test]
fn echo_client_rediscovers_handles_after_an_ota_role_handoff() {
    replay_echo_handoff(b"FR29READ");
}

#[test]
fn wrong_read_after_ota_handoff_counts_only_as_a_failed_round() {
    replay_echo_handoff(b"FR29REAE");
}

fn replay_echo_handoff(second_read: &[u8]) {
    use fr8029d_bringup::ota_roles::echo::{EchoCentral, SERVICE};

    let _guard = HOST.lock().unwrap();
    let control = RoleControl::new(RequestedRole::Central);
    let advertising = Cell::new(false);
    let scanning = Cell::new(false);
    let peer = PeerTraffic::default();
    let version = Version::new(8, 0xffff, 1);
    let hci = HciController::new_with_external_wake(Controller::new(
        Bench {
            advertising: &advertising,
            scanning: &scanning,
            peer: &peer,
        },
        version,
    ));
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 Model",
        advertising_data: &[2, 1, 6],
    };
    let central = EchoCentral::new();
    let ota = Ota {
        install: Cell::new(InstallState::Idle),
        publish_after_check: Cell::new(false),
    };
    let mut resources = Resources::new();
    let mut run = pin!(run_dual_role(
        &hci,
        &mut resources,
        identity,
        &control,
        &central,
        &ota,
        |_| {}
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || {
        let status = run.as_mut().poll(&mut cx);
        assert!(status.is_pending(), "{status:?}");
    };
    pump_until(&mut pump, || scanning.get());
    let address = Peer::new([7; 6], true);
    let mut advertised = [0; 18];
    advertised[..2].copy_from_slice(&[17, 7]);
    advertised[2..].copy_from_slice(&SERVICE);
    let mut padded = [0; 19];
    padded[1..].copy_from_slice(&advertised);
    for (kind, data) in [
        (
            ble_controller::LeAdvEventKind::AdvNonconnInd,
            advertised.as_slice(),
        ),
        (ble_controller::LeAdvEventKind::AdvInd, &[2, 1, 6][..]),
        (ble_controller::LeAdvEventKind::AdvInd, &advertised[..17]),
        (ble_controller::LeAdvEventKind::AdvInd, &padded),
    ] {
        peer.advertise(kind, address, data);
        for _ in 0..8 {
            pump();
        }
        assert!(peer.initiated.get().is_none());
    }
    // After yielding the only connection to the OTA role, rediscover the
    // profile even if the same external peripheral comes back with new handles.
    for (round, group, stale_handle) in [(1, 10, None), (2, 20, Some(12))] {
        peer.advertise(ble_controller::LeAdvEventKind::AdvInd, address, &advertised);
        pump_until(&mut pump, || peer.initiated.get().is_some());
        let (target, parameters) = peer.initiated.take().unwrap();
        assert_eq!(target, address);
        assert_eq!(parameters, ConnectionParameters::new(25, 0, 72).unwrap());
        peer.send(LinkEvent::CentralConnected(target, parameters));
        let response = if round == 1 { b"FR29READ" } else { second_read };
        reply_to_echo_peer(&peer, &mut pump, group, stale_handle, response);
        pump_until(&mut pump, || {
            central.completed() + central.failed() == round
        });
        if response != b"FR29READ" {
            assert_eq!((central.completed(), central.failed()), (1, 1));
            assert!(
                peer.replies.borrow().is_empty(),
                "unexpected CCCD or data write"
            );
            return;
        }
        control.request(RequestedRole::Maintenance);
        pump_until(&mut pump, || advertising.get());
        assert_eq!(control.phase(), Phase::Maintenance);
        assert_eq!(central.failed(), 0);
        assert!(!scanning.get());
        if round == 1 {
            control.request(RequestedRole::Central);
            pump_until(&mut pump, || scanning.get());
            assert_eq!(control.phase(), Phase::Central);
            assert!(!advertising.get());
        }
    }
}

fn reply_to_echo_peer(
    peer: &PeerTraffic,
    pump: &mut impl FnMut(),
    group: u8,
    stale_handle: Option<u8>,
    response: &[u8],
) {
    use fr8029d_bringup::ota_roles::echo::{SERVICE, VALUE};

    let value_handle = group + 2;
    let cccd_handle = group + 3;
    let mut read = false;
    let mut subscribed = false;
    loop {
        let (token, request) = peer.reply(pump);
        peer.send(LinkEvent::Acknowledged(token));
        match request.as_slice() {
            [0x02, _, _] => peer.att(&[3, 23, 0]),
            [0x06, 1, 0, 0xff, 0xff, 0, 0x28, uuid @ ..] if uuid == SERVICE => {
                peer.att(&[7, group, 0, cccd_handle, 0]);
            }
            [0x08, start, 0, end, 0, 3, 0x28] if *start == group && *end == cccd_handle => {
                let mut declaration = vec![9, 21, group + 1, 0, 0x1a, value_handle, 0];
                declaration.extend(VALUE);
                peer.att(&declaration);
            }
            [0x06 | 0x08, lo, hi, ..] => peer.att(&[1, request[0], *lo, *hi, 0x0a]),
            [0x04, start, 0, end, 0] if *start == cccd_handle && *end == cccd_handle => {
                peer.att(&[5, 1, cccd_handle, 0, 2, 0x29]);
            }
            [0x0a, handle, 0] if *handle == value_handle => {
                assert!(!read && !subscribed);
                read = true;
                peer.att(&[&[0x0b], response].concat());
                if response != b"FR29READ" {
                    return;
                }
            }
            [0x12, handle, 0, 1, 0] if *handle == cccd_handle => {
                assert!(read, "CCCD written before reading this connection's value");
                subscribed = true;
                peer.att(&[0x13]);
            }
            [0x12, handle, 0, data @ ..] if *handle == value_handle && data.len() == 20 => {
                assert!(subscribed);
                peer.att(&[0x13]);
                if let Some(stale_handle) = stale_handle {
                    peer.att(&[0x1b, stale_handle, 0, 0xff]);
                }
                peer.att(&[&[0x1b, value_handle, 0][..], data].concat());
            }
            [0x12, handle, 0, 0xa1, seq] if *handle == value_handle => {
                let value: Vec<_> = (0..27).map(|index| seq.wrapping_add(index)).collect();
                peer.att(&[0x13]);
                peer.att(&[&[0x1b, value_handle, 0][..], &value[..20]].concat());
                peer.att(&[&[0x1b, value_handle, 0][..], &value[20..]].concat());
                break;
            }
            other => panic!("unexpected request {other:02x?}"),
        }
    }
}

#[cfg(feature = "ota-release-auth")]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the two connected ATT transcripts together"
)]
fn signed_ota_drains_the_offer_reply_and_replays_the_proof_after_reconnect() {
    use moteframe_ota::release::{Envelope, ReleaseManifest, Role, Runtime, Target};
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};

    let _guard = HOST.lock().unwrap();
    let running = Slot::A;
    let target = Slot::B;
    let candidate = image(target, 0x1e, 4600);
    let prior = image(running, 0x90, 512);
    let digest = manifest(&candidate).unwrap();
    let class = *b"FR8029D EVB test";
    let body = ReleaseManifest::new(
        Target {
            class,
            layout: 2,
            runtime: Runtime::BareMetal,
            role: Role::DualRole,
            slot: target as u8,
        },
        2,
        digest,
    )
    .unwrap()
    .encode();
    let key = SigningKey::from_slice(&[3; 32]).unwrap();
    let signature: Signature = key.sign(&body);
    let proof = Envelope::new(body, signature.to_bytes().into()).encode();
    let mut nor = Nor::new(running, target, &prior);
    let initial_writes = nor.writes;
    let storage = RefCell::new(&mut nor);
    let policy = Policy {
        authorized: Cell::new(true),
        window: Cell::new(Poll::Ready(true)),
    };
    let ota = AbMaintenance::new_signed(
        &storage,
        running,
        class,
        Runtime::BareMetal,
        1,
        key.verifying_key(),
        &policy,
    );
    let control = RoleControl::new(RequestedRole::Maintenance);
    let advertising = Cell::new(false);
    let scanning = Cell::new(false);
    let central_entries = Cell::new(0);
    let scans = Cell::new(0);
    let central = Central {
        entries: &central_entries,
        scan_reports: &scans,
    };
    let connects = Cell::new(0);
    let disconnects = Cell::new(0);
    let peer = PeerTraffic::default();
    let version = Version::new(8, 0xffff, 1);
    let hci = HciController::new_with_external_wake(Controller::new(
        Bench {
            advertising: &advertising,
            scanning: &scanning,
            peer: &peer,
        },
        version,
    ));
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 signed test",
        advertising_data: &[2, 1, 6],
    };
    let mut resources = Resources::new();
    let mut app = pin!(run_dual_role(
        &hci,
        &mut resources,
        identity,
        &control,
        &central,
        &ota,
        |event| {
            match event {
                GattReport::Connected => connects.set(connects.get() + 1),
                GattReport::Disconnected => disconnects.set(disconnects.get() + 1),
                _ => {}
            }
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || {
        let status = app.as_mut().poll(&mut cx);
        assert!(status.is_pending(), "{status:?}");
    };
    pump_until(&mut pump, || advertising.get());
    peer.connect();
    pump_until(&mut pump, || connects.get() == 1);
    let mut find = vec![0x06, 1, 0, 0xff, 0xff, 0, 0x28];
    find.extend(0x2f8029e0_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes());
    peer.att(&find);
    let (token, group) = peer.reply(&mut pump);
    assert_eq!(group[0], 0x07);
    peer.send(LinkEvent::Acknowledged(token));
    let handle = (u16::from_le_bytes([group[1], group[2]]) + 2).to_le_bytes();

    let begin = [&[1][..], &digest[..8]].concat();
    peer.write(handle, &begin);
    let (reject, response) = peer.reply(&mut pump);
    assert_eq!(response, [0x01, 0x12, handle[0], handle[1], 0x13]);
    peer.send(LinkEvent::Acknowledged(reject));
    let chunks: Vec<_> = proof
        .chunks(18)
        .enumerate()
        .map(|(index, bytes)| [&[5, u8::try_from(index * 18).unwrap()][..], bytes].concat())
        .collect();
    let (last, prefix) = chunks.split_last().unwrap();
    // A mid-proof opcode change invalidates the staging buffer.
    peer.write_and_ack(&mut pump, handle, &chunks[0]);
    let mut mixed = chunks[1].clone();
    mixed[0] = 6;
    peer.write(handle, &mixed);
    let (reject, response) = peer.reply(&mut pump);
    assert_eq!(response, [0x01, 0x12, handle[0], handle[1], 0x13]);
    peer.send(LinkEvent::Acknowledged(reject));
    for frame in prefix {
        peer.write_and_ack(&mut pump, handle, frame);
    }
    peer.write(handle, last);
    let (staged, response) = peer.reply(&mut pump);
    assert_eq!(response, [0x13]);
    for _ in 0..10 {
        pump();
    }
    assert_eq!(disconnects.get(), 0);
    assert!(hci.has_active_connection());
    assert_eq!(initial_writes, storage.borrow().writes);

    peer.send(LinkEvent::Acknowledged(staged));
    pump_until(&mut pump, || disconnects.get() == 1 && advertising.get());
    peer.connect();
    pump_until(&mut pump, || connects.get() == 2);
    peer.write(handle, &begin);
    let (reject, response) = peer.reply(&mut pump);
    assert_eq!(response, [0x01, 0x12, handle[0], handle[1], 0x13]);
    peer.send(LinkEvent::Acknowledged(reject));
    let replay = |pump: &mut _| {
        for frame in &chunks {
            let mut frame = frame.clone();
            frame[0] = 6;
            peer.write_and_ack(pump, handle, &frame);
        }
    };
    #[cfg(feature = "ble-gatt-dle")]
    {
        peer.att(&[0x02, 247, 0]);
        let (token, response) = peer.reply(&mut pump);
        assert_eq!(response, [0x03, 247, 0]);
        peer.send(LinkEvent::Acknowledged(token));
    }
    replay(&mut pump);
    peer.write_and_ack(&mut pump, handle, &begin);
    let send_payload = |pump: &mut _, base: usize, limit: usize, chunk: usize| {
        for (index, bytes) in candidate[base..limit].chunks(chunk).enumerate() {
            let offset = u32::try_from(base + index * chunk).unwrap().to_le_bytes();
            let data = [&[2][..], &offset, bytes].concat();
            peer.write_and_ack(pump, handle, &data);
        }
    };
    let chunk = if cfg!(feature = "ble-gatt-dle") {
        239
    } else {
        15
    };
    send_payload(&mut pump, 0, 4500, chunk);
    peer.send(LinkEvent::Disconnected(0x08));
    pump_until(&mut pump, || disconnects.get() == 2 && advertising.get());
    peer.connect();
    pump_until(&mut pump, || connects.get() == 3);
    let resume = [&[4][..], &digest[..8], &4096_u32.to_le_bytes()].concat();
    let checkpoint = storage.borrow().writes;
    let reject = |pump: &mut _, frame: &[u8]| {
        peer.write(handle, frame);
        let (token, response) = peer.reply(pump);
        assert_eq!(response, [0x01, 0x12, handle[0], handle[1], 0x13]);
        peer.send(LinkEvent::Acknowledged(token));
        assert_eq!(storage.borrow().writes, checkpoint);
    };
    reject(&mut pump, &resume);
    for frame in prefix {
        let mut frame = frame.clone();
        frame[0] = 6;
        peer.write_and_ack(&mut pump, handle, &frame);
    }
    let mut changed = last.clone();
    changed[0] = 6;
    *changed.last_mut().unwrap() ^= 1;
    reject(&mut pump, &changed);
    reject(&mut pump, &resume);
    replay(&mut pump);
    let mut unaligned = resume.clone();
    unaligned[9] ^= 1;
    reject(&mut pump, &unaligned);
    peer.write_and_ack(&mut pump, handle, &resume);
    // Do not exchange ATT MTU again. Resume using the new connection's default.
    send_payload(&mut pump, 4096, candidate.len(), 15);
    peer.write_and_ack(&mut pump, handle, &[3]);
    assert_eq!(disconnects.get(), 2);
    let result = boot_journal::load(&mut *storage.borrow_mut())
        .unwrap()
        .unwrap();
    assert!(
        matches!(result.state.boot_action(), BootAction::PersistAttempt { trial, .. }
        if trial == descriptor(target, &candidate))
    );
}

#[path = "common/pool_pressure.rs"]
mod pool_pressure;
