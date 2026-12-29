#![allow(
    clippy::unwrap_used,
    reason = "Unexpected failure in the scripted Host fixture"
)]

extern crate std;

use super::super::{GattIdentity, GattReport, OtaReply, serve_maintenance};
use crate::ota_roles::{ExitCheck, MaintenanceOta};
use ble_controller::{
    Advertisement, ConnectionParameters, Controller, FrameKind, HciController, LinkBackend,
    LinkEvent, LinkFrame, Peer, RandomAddress, TxAdmission, Version,
};
use ble_host_trouble::{HostPacketPool, Resources, build, host::prelude::Connection};
use core::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::{
    collections::VecDeque,
    sync::{Mutex, TryLockError, mpsc},
    thread,
    vec::Vec,
};

// Both compact and extended TrouBLE pools are process-wide. Hold the lease
// across reconnects and until the runner, stack and resources have all dropped.
static HOST_POOL: Mutex<()> = Mutex::new(());

fn with_host(run: impl FnOnce(&mut Resources)) {
    let _lease = HOST_POOL.lock().unwrap_or_else(|poisoned| {
        // A panic during L2CAP reassembly can leave a fragment checked out.
        // Never run another scenario with a depleted pool.
        let lease = poisoned.into_inner();
        assert_pool_complete();
        HOST_POOL.clear_poison();
        lease
    });
    run(&mut Resources::new());
    assert_pool_complete();
}

fn assert_pool_complete() {
    use ble_host_trouble::host::PacketPool;

    let capacity = HostPacketPool::capacity();
    let packets: Vec<_> = (0..capacity)
        .filter_map(|_| HostPacketPool::allocate())
        .collect();
    assert_eq!(packets.len(), capacity, "maintenance Host leaked packets");
    assert!(HostPacketPool::allocate().is_none());
}

#[test]
fn parallel_maintenance_links_reuse_the_complete_packet_pool() {
    let scripts: &[fn(&mut Resources)] = &[
        replay_reply_loss_and_stop,
        replay_peripheral_reconnect,
        #[cfg(feature = "ble-gatt-dle")]
        replay_att_mtu_change,
    ];
    thread::scope(|scope| {
        with_host(|_| {
            // Keep the first fixture alive until all peers have checked for
            // contention. Release it before the scope joins the real replays.
            let (send, recv) = mpsc::channel();
            for &script in scripts {
                let send = send.clone();
                scope.spawn(move || {
                    let busy = matches!(HOST_POOL.try_lock(), Err(TryLockError::WouldBlock));
                    send.send(busy).unwrap();
                    drop(send);
                    with_host(script);
                });
            }
            drop(send);
            assert_eq!(recv.into_iter().filter(|&busy| busy).count(), scripts.len());
        });
    });
}

#[derive(Debug, Default)]
struct Radio {
    advertising: Cell<bool>,
    incoming: RefCell<VecDeque<LinkEvent>>,
    att: RefCell<VecDeque<(u32, Vec<u8>)>>,
    termination: Cell<Option<u32>>,
}

impl Radio {
    fn push(&self, event: LinkEvent) {
        self.incoming.borrow_mut().push_back(event);
    }

    fn connect(&self) {
        self.push(LinkEvent::Connected(
            Peer::new([7; 6], true),
            ConnectionParameters::new(60, 0, 200).unwrap(),
        ));
    }

    fn request(&self, bytes: &[u8]) {
        let mut frame = Vec::from([u8::try_from(bytes.len()).unwrap(), 0, 4, 0]);
        frame.extend_from_slice(bytes);
        self.push(LinkEvent::Received(
            LinkFrame::new(FrameKind::Start, &frame).unwrap(),
        ));
    }

    fn ota_handle(&self, pump: &mut impl FnMut()) -> u16 {
        let mut request = Vec::from([0x06, 0x01, 0x00, 0xff, 0xff, 0x00, 0x28]);
        request.extend_from_slice(&0x2f8029e0_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes());
        self.request(&request);
        let (token, bytes) = self.response(pump);
        assert_eq!(bytes[0], 0x07);
        assert_eq!(bytes.len(), 5);
        self.push(LinkEvent::Acknowledged(token));
        u16::from_le_bytes([bytes[1], bytes[2]]) + 2
    }

    fn response(&self, pump: &mut impl FnMut()) -> (u32, Vec<u8>) {
        pump_until(pump, || !self.att.borrow().is_empty());
        self.att.borrow_mut().pop_front().unwrap()
    }
}

#[derive(Debug)]
struct Bench<'a>(&'a Radio);

impl LinkBackend for Bench<'_> {
    type Error = ();

    fn reset(&mut self) -> Result<(), ()> {
        self.stop()
    }

    fn advertise(&mut self, _: &Advertisement) -> Result<(), ()> {
        self.0.advertising.set(true);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ()> {
        self.0.advertising.set(false);
        Ok(())
    }

    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        Ok(self.0.incoming.borrow_mut().pop_front())
    }

    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, ()> {
        let bytes = frame.payload();
        if frame.kind() == FrameKind::Start && bytes.get(2..4) == Some(&[4, 0]) {
            self.0
                .att
                .borrow_mut()
                .push_back((token, bytes[4..].into()));
        } else if frame.kind() == FrameKind::Control && bytes.first() == Some(&0x02) {
            self.0.termination.set(Some(token));
        } else {
            self.0.push(LinkEvent::Acknowledged(token));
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

fn pump_until(pump: &mut impl FnMut(), done: impl Fn() -> bool) {
    for _ in 0..256 {
        pump();
        if done() {
            return;
        }
    }
    panic!("the scripted radio stopped making progress");
}

struct TestOta<F>(RefCell<F>);

impl<F> MaintenanceOta for TestOta<F>
where
    F: FnMut(Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>) -> Poll<OtaReply>,
{
    fn poll_request(
        &self,
        request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>,
    ) -> Poll<OtaReply> {
        self.0.borrow_mut()(request)
    }

    fn poll_exit_check(&self, _: &mut Context<'_>) -> Poll<ExitCheck> {
        Poll::Pending
    }
}

#[test]
fn ota_reply_loss_resumes_and_local_stop_waits_for_real_disconnect() {
    with_host(replay_reply_loss_and_stop);
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep the two connections and the exercised wire sequence together"
)]
fn replay_reply_loss_and_stop(resources: &mut Resources) {
    let radio = Radio::default();
    let version = Version::new(8, 0xffff, 1);
    let address = RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap();
    let hci = HciController::new_with_external_wake(Controller::new(Bench(&radio), version));
    let identity = GattIdentity {
        address,
        version,
        name: "FR29 Model",
        advertising_data: &[2, 1, 6],
    };
    let stack = build(hci.borrowed(), resources, address);
    let mut host_runner = stack.runner();
    let mut host = pin!(host_runner.run());
    let requested_stop = Cell::new(false);
    let stopped = Cell::new(false);
    let links = Cell::new(0);
    let suspends = Cell::new(0);
    let writes = Cell::new(0);
    let saw_flash_wait = Cell::new(false);
    let flash_ready = Cell::new(false);
    let ota = |request: Option<(
        &ble_host_trouble::host::prelude::Connection<'_, ble_host_trouble::HostPacketPool>,
        &[u8],
        &Waker,
    )>| {
        if let Some((link, frame, _)) = request {
            assert!(link.is_connected());
            if frame != [0x91] {
                return Poll::Ready(OtaReply::Rejected);
            }
            if links.get() == 2 && !flash_ready.get() {
                saw_flash_wait.set(true);
                return Poll::Pending;
            }
            writes.set(writes.get() + 1);
            Poll::Ready(OtaReply::Accepted)
        } else {
            suspends.set(suspends.get() + 1);
            Poll::Ready(OtaReply::Rejected)
        }
    };
    let ota = TestOta(RefCell::new(ota));
    let mut app = pin!(serve_maintenance(
        &stack,
        &hci,
        identity,
        |report| {
            if report == GattReport::Connected {
                links.set(links.get() + 1);
            } else if report == GattReport::Disconnected {
                // Teardown reaches the actual Host event before the report.
                assert!(!hci.has_active_connection());
            }
        },
        &ota,
        poll_fn(|_| {
            if requested_stop.get() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }),
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || {
        hci.service().unwrap();
        assert!(host.as_mut().poll(&mut cx).is_pending());
        if !stopped.get()
            && let Poll::Ready(result) = app.as_mut().poll(&mut cx)
        {
            result.unwrap();
            stopped.set(true);
        }
    };

    pump_until(&mut pump, || radio.advertising.get());
    radio.connect();
    pump_until(&mut pump, || links.get() == 1);
    let [lo, hi] = radio.ota_handle(&mut pump).to_le_bytes();
    radio.request(&[0x52, lo, hi, 0x91]);
    for _ in 0..16 {
        pump();
    }
    assert_eq!(writes.get(), 0);
    assert!(radio.att.borrow().is_empty());

    radio.request(&[0x12, lo, hi, 0x90]);
    let (rejected_ack, response) = radio.response(&mut pump);
    assert_eq!(response, [0x01, 0x12, lo, hi, 0x13]);
    assert_eq!(writes.get(), 0);
    radio.push(LinkEvent::Acknowledged(rejected_ack));

    radio.request(&[0x12, lo, hi, 0x91]);
    let (_, first_response) = radio.response(&mut pump);
    assert_eq!(first_response, [0x13]);
    assert_eq!(writes.get(), 1);
    assert_eq!(suspends.get(), 0);
    radio.push(LinkEvent::Disconnected(0x08));
    pump_until(&mut pump, || suspends.get() == 1 && radio.advertising.get());

    radio.connect();
    pump_until(&mut pump, || links.get() == 2);
    radio.request(&[0x12, lo, hi, 0x91]);
    pump_until(&mut pump, || saw_flash_wait.get());
    requested_stop.set(true);
    for _ in 0..16 {
        pump();
    }
    assert!(radio.att.borrow().is_empty());
    assert!(!stopped.get());
    assert_eq!(radio.termination.get(), None);

    flash_ready.set(true);
    let (reply_ack, second_response) = radio.response(&mut pump);
    assert_eq!(second_response, [0x13]);
    assert_eq!(writes.get(), 2);
    for _ in 0..16 {
        pump();
    }
    assert!(!stopped.get());
    assert_eq!(radio.termination.get(), None);

    radio.push(LinkEvent::Acknowledged(reply_ack));
    pump_until(&mut pump, || radio.termination.get().is_some());
    assert!(!stopped.get());
    assert_eq!(suspends.get(), 1);

    radio.push(LinkEvent::Acknowledged(radio.termination.get().unwrap()));
    pump_until(&mut pump, || stopped.get());
    assert_eq!(suspends.get(), 2);
    assert!(hci.radio_quiet().unwrap());
}

#[test]
fn peripheral_runner_advertises_again_after_losing_an_ota_reply() {
    with_host(replay_peripheral_reconnect);
}

fn replay_peripheral_reconnect(resources: &mut Resources) {
    let radio = Radio::default();
    let address = RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap();
    let version = Version::new(8, 0xffff, 1);
    let identity = GattIdentity {
        address,
        version,
        name: "FR29 Peripheral Model",
        advertising_data: &[2, 1, 6],
    };
    let writes = Cell::new(0);
    let suspends = Cell::new(0);
    let links = Cell::new(0);
    let ota = TestOta(RefCell::new(
        |request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>| {
            if let Some((link, frame, _)) = request {
                assert!(link.is_connected());
                assert_eq!(frame, [0x91]);
                writes.set(writes.get() + 1);
            } else {
                suspends.set(suspends.get() + 1);
            }
            Poll::Ready(OtaReply::Accepted)
        },
    ));
    let hci = HciController::new_with_external_wake(Controller::new(Bench(&radio), version));
    let mut app = pin!(super::super::run_peripheral_maintenance(
        &hci,
        resources,
        identity,
        |report| {
            if report == GattReport::Connected {
                links.set(links.get() + 1);
            }
        },
        &ota,
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || assert!(app.as_mut().poll(&mut cx).is_pending());
    pump_until(&mut pump, || radio.advertising.get());
    radio.connect();
    pump_until(&mut pump, || links.get() == 1);
    let [lo, hi] = radio.ota_handle(&mut pump).to_le_bytes();
    radio.request(&[0x12, lo, hi, 0x91]);
    let (_, response) = radio.response(&mut pump);
    assert_eq!(response, [0x13]);
    radio.push(LinkEvent::Disconnected(0x08));
    pump_until(&mut pump, || suspends.get() == 1 && radio.advertising.get());

    radio.connect();
    pump_until(&mut pump, || links.get() == 2);
    radio.request(&[0x12, lo, hi, 0x91]);
    let (token, response) = radio.response(&mut pump);
    assert_eq!(response, [0x13]);
    radio.push(LinkEvent::Acknowledged(token));
    pump();
    assert_eq!(writes.get(), 2);
}

#[cfg(feature = "ble-gatt-dle")]
#[test]
fn ota_data_follows_the_att_mtu_of_each_connection() {
    with_host(replay_att_mtu_change);
}

#[cfg(feature = "ble-gatt-dle")]
fn replay_att_mtu_change(resources: &mut Resources) {
    let radio = Radio::default();
    let version = Version::new(9, 0xffff, 1);
    let identity = GattIdentity {
        address: RandomAddress::new([1, 2, 3, 4, 5, 0xc0]).unwrap(),
        version,
        name: "FR29 Peripheral Model",
        advertising_data: &[2, 1, 6],
    };
    let received = RefCell::new(Vec::new());
    let links = Cell::new(0);
    let ota = TestOta(RefCell::new(
        |request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>| {
            if let Some((link, frame, _)) = request {
                assert!(link.is_connected());
                received.borrow_mut().push(frame.to_vec());
            }
            Poll::Ready(OtaReply::Accepted)
        },
    ));
    let hci = HciController::new_with_external_wake(Controller::new(Bench(&radio), version));
    let mut app = pin!(super::super::run_peripheral_maintenance(
        &hci,
        resources,
        identity,
        |report| {
            if report == GattReport::Connected {
                links.set(links.get() + 1);
            }
        },
        &ota,
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = || assert!(app.as_mut().poll(&mut cx).is_pending());
    for (index, mtu) in [247_u8, 23].into_iter().enumerate() {
        pump_until(&mut pump, || radio.advertising.get());
        radio.connect();
        pump_until(&mut pump, || links.get() == index + 1);
        radio.request(&[0x02, mtu, 0]);
        let (token, response) = radio.response(&mut pump);
        assert_eq!(response, [0x03, mtu, 0], "connection {index}");
        radio.push(LinkEvent::Acknowledged(token));
        let [lo, hi] = radio.ota_handle(&mut pump).to_le_bytes();
        // Even on a legacy PHY/link length the Host must reassemble a long
        // ATT Write Request and deliver DATA exactly once, including the tail.
        let mut frame = Vec::from([mtu, 0, 4, 0, 0x12, lo, hi, 2, 0, 16, 0, 0]);
        frame.extend(0..mtu - 8);
        for (part, bytes) in frame.chunks(27).enumerate() {
            let kind = if part == 0 {
                FrameKind::Start
            } else {
                FrameKind::Continuation
            };
            radio.push(LinkEvent::Received(LinkFrame::new(kind, bytes).unwrap()));
            pump();
        }
        let (token, response) = radio.response(&mut pump);
        assert_eq!(response, [0x13]);
        assert_eq!(received.borrow().len(), index + 1);
        assert_eq!(received.borrow()[index], frame[7..]);
        radio.push(LinkEvent::Acknowledged(token));
        pump();
        radio.push(LinkEvent::Disconnected(0x08));
        pump();
    }
}
