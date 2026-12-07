//! Actual bt-hci command encoders, event decoders and cancellation behavior.
#![allow(clippy::unwrap_used, reason = "Unexpected test setup failure")]
use ble_controller::*;
use bt_hci::{
    cmd::{SyncCmd, controller_baseband::Reset, le::LeReadBufferSize},
    controller::Controller as _,
    data::{AclBroadcastFlag, AclPacket, AclPacketBoundary},
    param::ConnHandle,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};
#[derive(Debug, Default)]
struct State {
    events: VecDeque<LinkEvent>,
    lengths: Option<DataLength>,
    #[cfg(feature = "att-write-receipt")]
    acl_fragment_limit: Option<u8>,
    sent: Vec<(u32, LinkFrame)>,
    #[cfg(feature = "external-wake")]
    tx_backpressured: bool,
    #[cfg(feature = "external-wake")]
    poll_error: Option<()>,
    #[cfg(feature = "external-wake")]
    work_window_us: u32,
    #[cfg(feature = "external-wake")]
    advertising_window_us: u32,
    adv: usize,
    #[cfg(feature = "central")]
    initiator: Option<central::Initiator>,
    #[cfg(feature = "central")]
    scanner: Option<central::Scanner>,
    fail_advertise: bool,
    radio_active: bool,
    #[cfg(feature = "encryption")]
    random_calls: u8,
    #[cfg(feature = "encryption")]
    clock: u32,
    #[cfg(feature = "encryption")]
    key: Option<([u8; 16], [u8; 8])>,
    #[cfg(feature = "encryption")]
    transitions: Vec<EncryptionTransition>,
    #[cfg(feature = "encryption")]
    milestones: Vec<EncryptionObservation>,
    #[cfg(feature = "smp-trace")]
    smp: Vec<SmpObservation>,
    stops: usize,
}
#[derive(Clone, Debug, Default)]
struct Backend(Rc<RefCell<State>>);
impl LinkBackend for Backend {
    type Error = ();
    #[cfg(feature = "external-wake")]
    fn work_window_us(&mut self) -> u32 {
        self.0.borrow().work_window_us
    }
    #[cfg(feature = "external-wake")]
    fn advertising_work_window_us(&mut self) -> u32 {
        self.0.borrow().advertising_window_us
    }
    fn supports_data_length(&self) -> bool {
        self.0.borrow().lengths.is_some()
    }
    #[cfg(feature = "smp-trace")]
    fn smp_observed(&mut self, event: SmpObservation) {
        self.0.borrow_mut().smp.push(event);
    }
    #[cfg(feature = "encryption")]
    fn encryption_observed(&mut self, event: EncryptionObservation) {
        self.0.borrow_mut().milestones.push(event);
    }
    #[cfg(feature = "encryption")]
    fn supports_encryption(&self) -> bool {
        true
    }
    #[cfg(feature = "encryption")]
    fn fill_random(&mut self, out: &mut [u8]) -> Result<bool, ()> {
        let mut state = self.0.borrow_mut();
        state.random_calls += 1;
        if out.len() == 12 {
            out.copy_from_slice(&encryption_tests::PERIPHERAL_PART);
        } else {
            out.fill(state.random_calls);
        }
        Ok(true)
    }
    #[cfg(feature = "encryption")]
    fn install_session_key(&mut self, key: &[u8; 16], iv: &[u8; 8]) -> Result<bool, ()> {
        self.0.borrow_mut().key = Some((*key, *iv));
        Ok(true)
    }
    #[cfg(feature = "encryption")]
    fn transmit_encryption_control(
        &mut self,
        token: u32,
        frame: LinkFrame,
        direction: EncryptionTransition,
    ) -> Result<TxAdmission, ()> {
        let result = self.transmit(token, frame)?;
        if result == TxAdmission::Committed {
            self.0.borrow_mut().transitions.push(direction);
        }
        Ok(result)
    }
    #[cfg(feature = "encryption")]
    fn data_length_clock(&self) -> Option<u32> {
        Some(self.0.borrow().clock)
    }
    #[cfg(all(feature = "data-length", not(feature = "encryption")))]
    fn data_length_clock(&self) -> Option<u32> {
        Some(0)
    }
    fn data_length_updated(&mut self, limits: DataLength) {
        self.0.borrow_mut().lengths = Some(limits);
    }
    fn max_acl_fragment_len(&self) -> u8 {
        #[cfg(feature = "att-write-receipt")]
        if let Some(limit) = self.0.borrow().acl_fragment_limit {
            return limit;
        }
        if self.supports_data_length() { 251 } else { 27 }
    }
    fn reset(&mut self) -> Result<(), ()> {
        self.0.borrow_mut().events.clear();
        self.0.borrow_mut().radio_active = false;
        Ok(())
    }
    fn advertise(&mut self, _: &Advertisement) -> Result<(), ()> {
        let mut state = self.0.borrow_mut();
        state.adv += 1;
        state.radio_active = true;
        if state.fail_advertise {
            Err(())
        } else {
            Ok(())
        }
    }
    #[cfg(feature = "central")]
    fn initiate(&mut self, request: &Initiation) -> Result<bool, ()> {
        let mut state = self.0.borrow_mut();
        let Some(initiator) = &mut state.initiator else {
            return Ok(false);
        };
        initiator.pending = Some(*request);
        Ok(true)
    }
    #[cfg(feature = "central")]
    fn cancel_initiation(&mut self) -> Result<bool, ()> {
        Ok(self
            .0
            .borrow_mut()
            .initiator
            .as_mut()
            .and_then(|initiator| initiator.pending.take())
            .is_some())
    }
    #[cfg(feature = "central")]
    fn start_scan(&mut self, request: &ScanRequest) -> Result<bool, ()> {
        let mut state = self.0.borrow_mut();
        let Some(scanner) = &mut state.scanner else {
            return Ok(false);
        };
        scanner.request = Some(*request);
        Ok(true)
    }
    #[cfg(feature = "central")]
    fn stop_scan(&mut self) -> Result<(), ()> {
        let mut state = self.0.borrow_mut();
        state.scanner.as_mut().unwrap().request = None;
        state
            .events
            .retain(|event| !matches!(event, LinkEvent::AdvertisingReport(_)));
        Ok(())
    }
    fn stop(&mut self) -> Result<(), ()> {
        let mut state = self.0.borrow_mut();
        state.stops += 1;
        state.radio_active = false;
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        let mut state = self.0.borrow_mut();
        #[cfg(feature = "external-wake")]
        if let Some(error) = state.poll_error.take() {
            return Err(error);
        }
        Ok(state.events.pop_front())
    }
    fn transmit(&mut self, t: u32, f: LinkFrame) -> Result<TxAdmission, ()> {
        let mut state = self.0.borrow_mut();
        #[cfg(feature = "external-wake")]
        if state.tx_backpressured {
            return Ok(TxAdmission::Busy);
        }
        state.sent.push((t, f));
        Ok(TxAdmission::Committed)
    }
    fn connection_update(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    fn channel_map(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}

#[cfg(feature = "external-wake")]
mod external_wake {
    use super::*;
    use bt_hci::{
        cmd::{AsyncCmd, le::LeReadRemoteFeatures, link_control::Disconnect},
        param::DisconnectReason,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn external_hci() -> (HciController<Backend>, Backend) {
        let backend = Backend::default();
        let h = HciController::new_with_external_wake(Controller::new(
            backend.clone(),
            Version::new(8, 0xffff, 1),
        ));
        (h, backend)
    }

    fn connect(backend: &Backend) {
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Connected(
                Peer::new([7; 6], true),
                ConnectionParameters::new(24, 0, 72).unwrap(),
            ));
    }

    fn external_connected() -> (HciController<Backend>, Backend) {
        let (h, backend) = external_hci();
        run(Reset::new().exec(&h)).unwrap();
        advertise(&h);
        connect(&backend);
        h.service().unwrap();
        let mut buf = h.alloc_buf().unwrap();
        run(h.read(&mut buf)).unwrap();
        (h, backend)
    }

    #[test]
    fn synchronous_work_requires_a_fresh_grant_from_a_live_link() {
        use std::num::NonZeroU32;

        let (h, backend) = external_hci();
        let needed = NonZeroU32::new(120).unwrap();
        backend.0.borrow_mut().work_window_us = 120;
        assert_eq!(h.run_in_work_window(needed, || 9), None);
        run(Reset::new().exec(&h)).unwrap();
        advertise(&h);
        assert_eq!(h.run_in_work_window(needed, || 9), None);
        connect(&backend);
        h.service().unwrap();

        assert_eq!(h.run_in_work_window(needed, || 9), Some(9));
        backend.0.borrow_mut().work_window_us = 119;
        assert_eq!(
            h.run_in_work_window(needed, || panic!("insufficient window")),
            None::<()>
        );

        {
            let mut state = backend.0.borrow_mut();
            state.work_window_us = 120;
            state.poll_error = Some(());
        }
        assert!(h.service().is_err());
        assert_eq!(h.work_window_us(), 0);
        assert_eq!(
            h.run_in_work_window(needed, || panic!("faulted controller")),
            None::<()>
        );
    }

    #[test]
    fn board_work_can_continue_before_and_between_connections_without_granting_flash_time() {
        let (h, backend) = external_hci();
        assert_eq!(h.board_work_window_us(2000), 0);
        run(Reset::new().exec(&h)).unwrap();
        assert_eq!(h.board_work_window_us(2000), 2000);
        assert_eq!(h.work_window_us(), 0);
        advertise(&h);
        assert_eq!(h.board_work_window_us(2000), 0);
        {
            let mut state = backend.0.borrow_mut();
            state.advertising_window_us = 1234;
            state.work_window_us = 5100;
        }
        assert_eq!(h.board_work_window_us(2000), 1234);
        backend.0.borrow_mut().advertising_window_us = 27;
        assert_eq!(h.board_work_window_us(2000), 27);
        assert_eq!(h.work_window_us(), 0);
        connect(&backend);
        h.service().unwrap();
        // Link transitions still waiting for the Host take priority.
        assert_eq!(h.board_work_window_us(2000), 0);
        let mut buf = h.alloc_buf().unwrap();
        run(h.read(&mut buf)).unwrap();
        assert_eq!(h.board_work_window_us(2000), 5100);
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Disconnected(0x08));
        h.service().unwrap();
        assert_eq!(h.board_work_window_us(2000), 0);
        run(h.read(&mut buf)).unwrap();
        assert_eq!(h.board_work_window_us(2000), 2000);
        advertise(&h);
        assert_eq!(h.board_work_window_us(2000), 27);
        backend.0.borrow_mut().poll_error = Some(());
        assert!(h.service().is_err());
        assert_eq!(h.board_work_window_us(2000), 0);
    }

    #[test]
    fn external_link_remains_active_until_termination_is_acknowledged() {
        let (h, backend) = external_connected();
        assert!(h.has_active_connection());
        h.command(0x0406, &[1, 0, 0x13]).unwrap();
        h.service().unwrap();
        assert!(h.has_active_connection());
        let (token, frame) = backend.0.borrow().sent[0];
        assert_eq!(frame.payload(), &[0x02, 0x13]);
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Acknowledged(token));
        h.service().unwrap();
        assert!(!h.has_active_connection());
    }

    #[derive(Default)]
    struct WakeCount(AtomicUsize);
    impl std::task::Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn counting_waker() -> (Arc<WakeCount>, Waker) {
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(count.clone());
        (count, waker)
    }

    #[test]
    fn external_reader_waits_for_board_service_to_stage_an_event() {
        let (h, backend) = external_hci();
        run(Reset::new().exec(&h)).unwrap();
        advertise(&h);
        let borrowed = h.borrowed();
        let mut buf = borrowed.alloc_buf().unwrap();
        let (counter, waker) = counting_waker();
        let mut read = pin!(borrowed.read(&mut buf));
        let mut cx = Context::from_waker(&waker);

        assert!(read.as_mut().poll(&mut cx).is_pending());
        h.service().unwrap();
        run(LeReadBufferSize::new().exec(&borrowed)).unwrap();
        assert!(matches!(
            run(LeReadRemoteFeatures::new(ConnHandle::new(1)).exec(&borrowed)),
            Err(bt_hci::cmd::Error::Hci(bt_hci::param::Error::UNKNOWN_CMD))
        ));
        assert_eq!(counter.0.load(Ordering::Relaxed), 0);

        connect(&backend);
        assert!(read.as_mut().poll(&mut cx).is_pending());
        h.service().unwrap();
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(
        bt_hci::ControllerToHostPacket::Event(event)
    )) if event.kind == bt_hci::event::EventKind::Le));
        run(Disconnect::new(
            ConnHandle::new(1),
            DisconnectReason::RemoteUserTerminatedConn,
        )
        .exec(&borrowed))
        .unwrap();
        h.service().unwrap();
        assert_eq!(backend.0.borrow().sent[0].1.payload(), &[2, 0x13]);
    }

    #[test]
    fn external_reader_services_bounded_batches_through_masked_events() {
        let (h, backend) = external_connected();
        h.command(0x2001, &[0; 8]).unwrap();
        let parameters = ConnectionParameters::new(24, 0, 72).unwrap();
        let frame = LinkFrame::new(FrameKind::Start, &[0, 0, 4, 0]).unwrap();
        backend
            .0
            .borrow_mut()
            .events
            .extend([LinkEvent::ParametersUpdated(parameters); 16]);
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Received(frame));
        let (counter, waker) = counting_waker();
        let mut cx = Context::from_waker(&waker);
        let mut buf = h.alloc_buf().unwrap();
        let mut read = pin!(h.read(&mut buf));
        assert!(read.as_mut().poll(&mut cx).is_pending());

        for (remaining, wake_count) in [(9, 1), (1, 2)] {
            h.service().unwrap();
            assert_eq!(backend.0.borrow().events.len(), remaining);
            assert!(read.as_mut().poll(&mut cx).is_pending());
            assert_eq!(counter.0.load(Ordering::Relaxed), wake_count);
        }
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 3);
        assert!(matches!(read.as_mut().poll(&mut cx), Poll::Ready(Ok(
        bt_hci::ControllerToHostPacket::Acl(packet)
    )) if packet.data() == frame.payload()));
    }

    #[test]
    fn external_writer_waits_for_real_ack_at_acl_credit_limit() {
        let (h, backend) = external_connected();
        let packet = AclPacket::new(
            ConnHandle::new(1),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &[0, 0, 4, 0],
        );
        for _ in 0..4 {
            run(h.write_acl_data(&packet)).unwrap();
        }
        let (counter, waker) = counting_waker();
        let mut cx = Context::from_waker(&waker);
        let mut write = pin!(h.write_acl_data(&packet));
        assert!(write.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(
            run(h.write_acl_data(&packet)),
            Err(HciError::Busy)
        ));
        backend.0.borrow_mut().tx_backpressured = true;
        h.service().unwrap();
        assert_eq!(backend.0.borrow().sent.len(), 0);
        backend.0.borrow_mut().tx_backpressured = false;
        h.service().unwrap();

        let token = backend.0.borrow().sent[0].0;
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Acknowledged(token + 1));
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 0);

        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Acknowledged(token));
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        assert!(matches!(write.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        assert_eq!(backend.0.borrow().sent.len(), 2);
    }

    #[cfg(feature = "att-write-receipt")]
    #[test]
    fn external_receipt_wakes_on_final_ack_with_a_staged_hci_event_or_on_disconnect() {
        let (h, backend) = external_connected();
        let packet = AclPacket::new(
            ConnHandle::new(1),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &[1, 0, 4, 0, 0x13],
        );
        let mut receipt = h
            .arm_att_write_receipt(1, AttWriteReply::Any { handle: 0x1234 })
            .unwrap();
        let (counter, waker) = counting_waker();
        let mut cx = Context::from_waker(&waker);
        {
            let mut wait = pin!(receipt.wait());
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            run(h.write_acl_data(&packet)).unwrap();
            backend.0.borrow_mut().tx_backpressured = true;
            h.service().unwrap();
            assert_eq!(backend.0.borrow().sent.len(), 0);
            assert_eq!(counter.0.load(Ordering::Relaxed), 0);
            {
                let mut radio = backend.0.borrow_mut();
                radio.tx_backpressured = false;
                radio.events.push_back(LinkEvent::Received(
                    LinkFrame::new(FrameKind::Start, &[1, 0, 4, 0, 0x0a]).unwrap(),
                ));
            }
            h.service().unwrap(); // A staged ACL already keeps HCI read readiness true.
            assert_eq!(counter.0.load(Ordering::Relaxed), 0);
            let token = backend.0.borrow().sent[0].0;
            backend
                .0
                .borrow_mut()
                .events
                .push_back(LinkEvent::Acknowledged(token));
            h.service().unwrap();
            assert_eq!(counter.0.load(Ordering::Relaxed), 1);
            assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        }
        drop(receipt);

        let mut receipt = h.arm_att_write_receipt(1, AttWriteReply::Accepted).unwrap();
        let mut wait = pin!(receipt.wait());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Disconnected(0x08));
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 2);
        assert!(matches!(
            wait.as_mut().poll(&mut cx),
            Poll::Ready(Err(HciError::Controller(ControllerError::State)))
        ));
    }

    #[cfg(feature = "att-write-receipt")]
    #[test]
    fn bounded_peripheral_retirement_delivers_end_before_reporting_idle() {
        let (h, backend) = external_connected();
        assert!(h.has_active_connection());
        h.retire_link_for_handoff(ble_controller::ConnectionRole::Peripheral)
            .unwrap();
        assert_eq!(backend.0.borrow().stops, 1);
        assert!(!h.has_active_connection());
        assert!(!h.radio_quiet().unwrap());
        let mut bytes = h.alloc_buf().unwrap();
        let bt_hci::ControllerToHostPacket::Event(ended) = run(h.read(&mut bytes)).unwrap() else {
            panic!("missing disconnection event");
        };
        assert_eq!(ended.kind, bt_hci::event::EventKind::DisconnectionComplete);
        assert_eq!(ended.data, &[0, 1, 0, 0x16]);
        assert!(h.radio_quiet().unwrap());
    }

    #[test]
    fn external_waiter_cancellation_releases_wakers_and_disconnect_invalidates_write() {
        let (h, backend) = external_connected();
        let packet = AclPacket::new(
            ConnHandle::new(1),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &[0, 0, 4, 0],
        );
        for _ in 0..4 {
            run(h.write_acl_data(&packet)).unwrap();
        }
        let (cancelled, old_waker) = counting_waker();
        let mut buf = h.alloc_buf().unwrap();
        {
            let mut read = pin!(h.read(&mut buf));
            let mut write = pin!(h.write_acl_data(&packet));
            let mut cx = Context::from_waker(&old_waker);
            assert!(read.as_mut().poll(&mut cx).is_pending());
            assert!(write.as_mut().poll(&mut cx).is_pending());
        }
        assert_eq!(Arc::strong_count(&cancelled), 2);

        let (counter, waker) = counting_waker();
        let mut write = pin!(h.write_acl_data(&packet));
        let mut cx = Context::from_waker(&waker);
        assert!(write.as_mut().poll(&mut cx).is_pending());
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Disconnected(0x13));
        h.service().unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        assert_eq!(cancelled.0.load(Ordering::Relaxed), 0);
        h.command(0x200a, &[1]).unwrap();
        connect(&backend);
        h.service().unwrap();
        assert_eq!(backend.0.borrow().sent.len(), 0);
        let next = AclPacket::new(
            ConnHandle::new(2),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &[0, 0, 4, 0],
        );
        for _ in 0..4 {
            run(h.write_acl_data(&next)).unwrap();
        }
        let (next_counter, next_waker) = counting_waker();
        let mut next_cx = Context::from_waker(&next_waker);
        let mut next_write = pin!(h.write_acl_data(&next));
        assert!(next_write.as_mut().poll(&mut next_cx).is_pending());
        assert!(matches!(
            write.as_mut().poll(&mut cx),
            Poll::Ready(Err(HciError::Controller(ControllerError::State)))
        ));
        h.service().unwrap();
        let token = backend.0.borrow().sent[0].0;
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Acknowledged(token));
        h.service().unwrap();
        assert_eq!(next_counter.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            next_write.as_mut().poll(&mut next_cx),
            Poll::Ready(Ok(()))
        ));
    }

    #[test]
    fn external_reader_waits_for_reset_then_observes_service_fault() {
        let (h, backend) = external_hci();
        let (counter, waker) = counting_waker();
        let mut cx = Context::from_waker(&waker);
        let mut buf = h.alloc_buf().unwrap();
        let mut read = pin!(h.read(&mut buf));
        assert!(read.as_mut().poll(&mut cx).is_pending());
        h.service().unwrap();
        run(Reset::new().exec(&h)).unwrap();
        assert_eq!(counter.0.load(Ordering::Relaxed), 0);
        backend.0.borrow_mut().poll_error = Some(());
        assert!(matches!(
            h.service(),
            Err(HciError::Controller(ControllerError::Backend(())))
        ));
        assert!(matches!(
            h.service(),
            Err(HciError::Controller(ControllerError::Faulted))
        ));
        assert_eq!(counter.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            read.as_mut().poll(&mut cx),
            Poll::Ready(Err(HciError::Controller(ControllerError::Faulted)))
        ));
    }
}

fn run<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("expected immediate readiness"),
    }
}
fn setup() -> (HciController<Backend>, Backend) {
    let b = Backend::default();
    let h = HciController::new(Controller::new(b.clone(), Version::new(0xff, 0xffff, 1)));
    run(Reset::new().exec(&h)).unwrap();
    (h, b)
}
fn configure(h: &HciController<Backend>) {
    h.command(0x0c01, &u64::MAX.to_le_bytes()).unwrap();
    h.command(0x2001, &u64::MAX.to_le_bytes()).unwrap();
    h.command(0x2005, &[1, 2, 3, 4, 5, 0xc0]).unwrap();
    h.command(0x2006, &[160, 0, 160, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0])
        .unwrap();
}
fn advertise(h: &HciController<Backend>) {
    configure(h);
    h.command(0x200a, &[1]).unwrap();
}

#[test]
fn reset_waits_for_the_first_poll() {
    let (h, backend) = setup();
    advertise(&h);
    let reset = Reset::new();
    drop(reset.exec(&h));
    assert!(backend.0.borrow().radio_active);

    let pending = reset.exec(&h);
    assert!(backend.0.borrow().radio_active);
    run(pending).unwrap();
    assert!(!backend.0.borrow().radio_active);
}

#[test]
fn async_command_observes_controller_state_at_first_poll() {
    use bt_hci::{
        cmd::{AsyncCmd, le::LeReadRemoteFeatures},
        param::Error,
    };

    let h = HciController::new(Controller::new(
        Backend::default(),
        Version::new(8, 0xffff, 1),
    ));
    let query = LeReadRemoteFeatures::new(ConnHandle::new(1));
    assert!(matches!(
        run(query.exec(&h)),
        Err(bt_hci::cmd::Error::Hci(Error::CMD_DISALLOWED))
    ));

    let pending = query.exec(&h);
    run(Reset::new().exec(&h)).unwrap();
    assert!(matches!(
        run(pending),
        Err(bt_hci::cmd::Error::Hci(Error::UNKNOWN_CMD))
    ));
}

#[test]
fn sync_and_iso_writes_report_unsupported_on_the_first_poll() {
    use bt_hci::{
        FromHciBytes,
        data::{IsoPacket, SyncPacket},
    };

    let (h, _) = setup();
    let sync = SyncPacket::from_hci_bytes_complete(&[1, 0, 0]).unwrap();
    let iso = IsoPacket::from_hci_bytes_complete(&[1, 0x10, 0, 0]).unwrap();
    assert!(matches!(
        run(h.write_sync_data(&sync)),
        Err(HciError::Unsupported)
    ));
    assert!(matches!(
        run(h.write_iso_data(&iso)),
        Err(HciError::Unsupported)
    ));
}

#[test]
fn test_should_use_real_typed_startup_commands_and_reject_unsupported_before_side_effects() {
    let (h, b) = setup();
    let r = run(LeReadBufferSize::new().exec(&h)).unwrap();
    let len = r.le_acl_data_packet_length;
    assert_eq!(len, 27);
    assert_eq!(r.total_num_le_acl_data_packets, 4);
    assert!(h.command(0x2006, &[0; 15]).is_err());
    assert!(h.command(0x2041, &[]).is_err());
    assert_eq!(b.0.borrow().adv, 0);
    advertise(&h);
    assert_eq!(b.0.borrow().adv, 1);
    assert!(h.command(0x2005, &[6, 5, 4, 3, 2, 0xc0]).is_err());
}
#[test]
fn test_should_deliver_real_hci_connection_acl_and_ack_credit_events() {
    let (h, b) = setup();
    advertise(&h);
    b.0.borrow_mut().events.push_back(LinkEvent::Connected(
        Peer::new([7; 6], true),
        ConnectionParameters::new(24, 0, 72).unwrap(),
    ));
    let mut buf = h.alloc_buf().unwrap();
    let connection = run(h.read(&mut buf)).unwrap();
    assert!(matches!(
        connection,
        bt_hci::ControllerToHostPacket::Event(_)
    ));
    let frame = LinkFrame::new(FrameKind::Start, &[1, 0, 4, 0, 0x0a]).unwrap();
    b.0.borrow_mut()
        .events
        .push_back(LinkEvent::Received(frame));
    match run(h.read(&mut buf)).unwrap() {
        bt_hci::ControllerToHostPacket::Acl(p) => {
            assert_eq!(p.handle().into_inner(), 1);
            assert_eq!(p.boundary_flag(), AclPacketBoundary::FirstFlushable);
            assert_eq!(p.data(), frame.payload());
        }
        _ => panic!("expected ACL"),
    }
    let packet = AclPacket::new(
        ConnHandle::new(1),
        AclPacketBoundary::FirstNonFlushable,
        AclBroadcastFlag::PointToPoint,
        frame.payload(),
    );
    run(h.write_acl_data(&packet)).unwrap();
    h.service().unwrap();
    assert_eq!(b.0.borrow().sent.len(), 1);
    h.command(0x0c01, &[0; 8]).unwrap(); // Credit accounting cannot be masked away.
    let token = b.0.borrow().sent[0].0;
    b.0.borrow_mut()
        .events
        .push_back(LinkEvent::Acknowledged(token));
    let event = run(h.read(&mut buf)).unwrap();
    assert!(
        matches!(event,bt_hci::ControllerToHostPacket::Event(e) if e.kind==bt_hci::event::EventKind::NumberOfCompletedPackets)
    );
}
#[test]
fn test_should_release_cancelled_read_and_reject_invalid_acl_without_ownership_transfer() {
    let (h, _) = setup();
    let mut a = h.alloc_buf().unwrap();
    let mut b = h.alloc_buf().unwrap();
    {
        let mut pending = pin!(h.read(&mut a));
        assert!(
            pending
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert!(run(h.read(&mut b)).is_err());
    }
    let mut pending = pin!(h.read(&mut b));
    assert!(
        pending
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    let packet = AclPacket::new(
        ConnHandle::new(1),
        AclPacketBoundary::Complete,
        AclBroadcastFlag::PointToPoint,
        &[0; 4],
    );
    assert!(run(h.write_acl_data(&packet)).is_err());
}

#[test]
fn test_should_wait_for_host_reset_when_rx_future_is_polled_first() {
    let h = HciController::new(Controller::new(
        Backend::default(),
        Version::new(8, 0xffff, 1),
    ));
    let mut buf = h.alloc_buf().unwrap();
    let mut read = pin!(h.read(&mut buf));
    assert!(
        read.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    run(Reset::new().exec(&h)).unwrap();
    assert!(
        read.as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
}

#[test]
fn test_should_keep_partial_advertising_failure_latched_even_for_disable() {
    let (h, b) = setup();
    configure(&h);
    b.0.borrow_mut().fail_advertise = true;
    assert!(h.command(0x200a, &[1]).is_err());
    assert!(b.0.borrow().radio_active);
    assert!(matches!(
        h.command(0x200a, &[0]),
        Err(bt_hci::cmd::Error::Io(HciError::Controller(
            ControllerError::Faulted
        )))
    ));
    assert!(h.command(0x2005, &[6, 5, 4, 3, 2, 0xc0]).is_err());
    assert_eq!(b.0.borrow().stops, 0);
    run(Reset::new().exec(&h)).unwrap();
    assert!(!b.0.borrow().radio_active);
    assert!(h.command(0x200a, &[0]).is_ok());
}
std::thread_local! {static REENTER: RefCell<Option<Rc<HciController<Backend>>>>=const {RefCell::new(None)};}
struct DropReentry;
impl std::task::Wake for DropReentry {
    fn wake(self: std::sync::Arc<Self>) {
        REENTER.with(|slot| {
            if let Some(h) = slot.borrow().as_ref() {
                assert!(h.command(0x2002, &[]).is_ok());
            }
        });
    }
}
impl Drop for DropReentry {
    fn drop(&mut self) {
        REENTER.with(|slot| {
            if let Some(h) = slot.borrow().as_ref() {
                assert!(h.command(0x2002, &[]).is_ok());
            }
        });
    }
}
#[test]
fn test_should_replace_cancelled_reader_waker_without_borrow_during_destructor_reentry() {
    let (h, _) = setup();
    let h = Rc::new(h);
    REENTER.with(|slot| *slot.borrow_mut() = Some(h.clone()));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut a = h.alloc_buf().unwrap();
        let w = Waker::from(std::sync::Arc::new(DropReentry));
        {
            let mut first = pin!(h.read(&mut a));
            assert!(
                first
                    .as_mut()
                    .poll(&mut Context::from_waker(&w))
                    .is_pending()
            );
        }
        drop(w); // The adapter now owns the last safe Wake reference.
        let mut b = h.alloc_buf().unwrap();
        let mut second = pin!(h.read(&mut b));
        assert!(
            second
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }));
    REENTER.with(|slot| {
        slot.borrow_mut().take();
    });
    assert!(result.is_ok());
}

#[test]
fn test_should_replace_cancelled_writer_waker_without_borrow_during_destructor_reentry() {
    let (h, backend) = setup();
    advertise(&h);
    backend
        .0
        .borrow_mut()
        .events
        .push_back(LinkEvent::Connected(
            Peer::new([1; 6], true),
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
    let mut buf = h.alloc_buf().unwrap();
    run(h.read(&mut buf)).unwrap();
    let h = Rc::new(h);
    REENTER.with(|slot| *slot.borrow_mut() = Some(h.clone()));
    let packet = AclPacket::new(
        ConnHandle::new(1),
        AclPacketBoundary::FirstNonFlushable,
        AclBroadcastFlag::PointToPoint,
        &[0, 0, 4, 0],
    );
    for _ in 0..4 {
        run(h.write_acl_data(&packet)).unwrap();
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let w = Waker::from(std::sync::Arc::new(DropReentry));
        {
            let mut first = pin!(h.write_acl_data(&packet));
            assert!(
                first
                    .as_mut()
                    .poll(&mut Context::from_waker(&w))
                    .is_pending()
            );
        }
        drop(w);
        let mut second = pin!(h.write_acl_data(&packet));
        assert!(
            second
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }));
    REENTER.with(|slot| {
        slot.borrow_mut().take();
    });
    assert!(result.is_ok());
}

#[cfg(feature = "data-length")]
#[test]
fn negotiates_and_transfers_full_hci_acl_payload_both_ways() {
    let (h, b) = setup();
    assert!(h.command(0x202f, &[]).is_err());
    b.0.borrow_mut().lengths = Some(DataLength::LEGACY);
    assert_eq!(h.command(0x2002, &[]).unwrap().as_slice(), &[251, 0, 4]);
    assert_eq!(h.command(0x2003, &[]).unwrap().as_slice()[0] & 0x20, 0x20);
    assert_eq!(
        h.command(0x202f, &[]).unwrap().as_slice(),
        &[251, 0, 72, 8, 251, 0, 72, 8]
    );
    let default = h.command(0x2023, &[]).unwrap();
    advertise(&h);
    b.0.borrow_mut().events.push_back(LinkEvent::Connected(
        Peer::new([7; 6], true),
        ConnectionParameters::new(24, 0, 72).unwrap(),
    ));
    let mut buf = h.alloc_buf().unwrap();
    run(h.read(&mut buf)).unwrap();
    let (token, request) = b.0.borrow().sent[0];
    assert_eq!(request.payload(), &[0x14, 251, 0, 72, 8, 251, 0, 72, 8]);
    assert_eq!(&request.payload()[5..], default.as_slice());
    let rsp = LinkEvent::Received(
        LinkFrame::new(FrameKind::Control, &[0x15, 251, 0, 72, 8, 251, 0, 72, 8]).unwrap(),
    );
    b.0.borrow_mut()
        .events
        .extend([LinkEvent::Acknowledged(token), rsp]);
    let changed = run(h.read(&mut buf)).unwrap();
    assert!(
        matches!(changed, bt_hci::ControllerToHostPacket::Event(e) if e.kind == bt_hci::event::EventKind::Le && e.data == [7,1,0,251,0,72,8,251,0,72,8])
    );
    let bytes: Vec<u8> = (0..251).collect();
    let frame = LinkFrame::new(FrameKind::Start, &bytes).unwrap();
    let packet = AclPacket::new(
        ConnHandle::new(1),
        AclPacketBoundary::FirstNonFlushable,
        AclBroadcastFlag::PointToPoint,
        &bytes,
    );
    run(h.write_acl_data(&packet)).unwrap();
    h.service().unwrap();
    assert_eq!(b.0.borrow().sent[1].1, frame);
    let token = b.0.borrow().sent[1].0;
    b.0.borrow_mut()
        .events
        .extend([LinkEvent::Received(frame), LinkEvent::Acknowledged(token)]);
    assert!(
        matches!(run(h.read(&mut buf)).unwrap(), bt_hci::ControllerToHostPacket::Acl(p) if p.data() == bytes)
    );
    assert!(
        matches!(run(h.read(&mut buf)).unwrap(), bt_hci::ControllerToHostPacket::Event(e) if e.kind == bt_hci::event::EventKind::NumberOfCompletedPackets)
    );
}

#[cfg(feature = "data-length")]
#[test]
fn asymmetric_data_length_reports_transmit_then_receive_limits_to_the_host() {
    let (h, b) = setup();
    b.0.borrow_mut().lengths = Some(DataLength::MAX);
    // Suggest TX 100 octets / 2000 µs; RX remains 251 octets / 2120 µs.
    h.command(0x2024, &[100, 0, 0xd0, 0x07]).unwrap();
    advertise(&h);
    b.0.borrow_mut().events.push_back(LinkEvent::Connected(
        Peer::new([7; 6], true),
        ConnectionParameters::new(24, 0, 72).unwrap(),
    ));
    let mut buf = h.alloc_buf().unwrap();
    run(h.read(&mut buf)).unwrap();

    let (token, request) = b.0.borrow().sent[0];
    // On the radio LL_LENGTH_REQ advertises RX first, then TX.
    assert_eq!(request.payload(), &[0x14, 251, 0, 0x48, 8, 100, 0, 0xd0, 7]);
    let peer_response = LinkFrame::new(
        FrameKind::Control,
        &[0x15, 251, 0, 0x48, 8, 251, 0, 0x48, 8],
    )
    .unwrap();
    b.0.borrow_mut().events.extend([
        LinkEvent::Acknowledged(token),
        LinkEvent::Received(peer_response),
    ]);

    let bt_hci::ControllerToHostPacket::Event(event) = run(h.read(&mut buf)).unwrap() else {
        panic!("expected an HCI LE Data Length Change event");
    };
    assert_eq!(event.kind, bt_hci::event::EventKind::Le);
    // Subevent, handle 1, effective TX octets/time, effective RX octets/time.
    assert_eq!(event.data, [0x07, 1, 0, 100, 0, 0xd0, 7, 251, 0, 0x48, 8]);
}

#[cfg(feature = "data-length")]
#[test]
fn host_suggestions_survive_disconnect_and_reset_to_the_hci_default() {
    let (h, b) = setup();
    b.0.borrow_mut().lengths = Some(DataLength::MAX);
    assert_eq!(h.command(0x2023, &[]).unwrap().as_slice(), &[251, 0, 72, 8]);
    assert!(h.command(0x2024, &[26, 0, 72, 8]).is_err());
    assert!(h.command(0x2024, &[251, 0, 71, 1]).is_err());
    let suggestion = [100, 0, 0x00, 0x10];
    h.command(0x2024, &suggestion).unwrap();
    assert_eq!(h.command(0x2023, &[]).unwrap().as_slice(), suggestion);
    let mut buf = h.alloc_buf().unwrap();
    for handle in [1, 2] {
        advertise(&h);
        b.0.borrow_mut().events.push_back(LinkEvent::Connected(
            Peer::new([7; 6], true),
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
        run(h.read(&mut buf)).unwrap();
        assert_eq!(b.0.borrow().lengths, Some(DataLength::LEGACY));
        let (token, request) = *b.0.borrow().sent.last().unwrap();
        assert_eq!(request.payload(), &[0x14, 251, 0, 72, 8, 100, 0, 72, 8]);
        let rejected = LinkFrame::new(FrameKind::Control, &[7, 0x14]).unwrap();
        b.0.borrow_mut().events.extend([
            LinkEvent::Acknowledged(token),
            LinkEvent::Received(rejected),
        ]);
        h.service().unwrap();
        assert!(h.command(0x2022, &[handle, 0, 251, 0, 72, 8]).is_err());
        b.0.borrow_mut()
            .events
            .push_back(LinkEvent::Disconnected(0x13));
        run(h.read(&mut buf)).unwrap();
    }
    run(Reset::new().exec(&h)).unwrap();
    assert_eq!(h.command(0x2023, &[]).unwrap().as_slice(), &[251, 0, 72, 8]);
}

#[cfg(feature = "encryption")]
mod encryption_tests {
    use super::*;
    #[test]
    fn security_host_boot_accepts_rpa_timeout_and_gets_fresh_randomness() {
        let (host, _) = setup();
        assert!(host.command(0x202e, &900_u16.to_le_bytes()).is_ok());
        assert!(host.command(0x202e, &0_u16.to_le_bytes()).is_err());
        assert!(host.command(0x202e, &0xa1b9_u16.to_le_bytes()).is_err());
        let first = run(bt_hci::cmd::le::LeRand::new().exec(&host)).unwrap();
        let second = run(bt_hci::cmd::le::LeRand::new().exec(&host)).unwrap();
        assert_ne!(first, second);
    }

    // Bluetooth Core 6.0, Vol 6, Part C, section 1: encryption start sample data.
    const ENC_REQ: [u8; 23] = [
        3, 0x90, 0x78, 0x56, 0x34, 0x12, 0xef, 0xcd, 0xab, 0x74, 0x24, 0x13, 0x02, 0xf1, 0xe0,
        0xdf, 0xce, 0xbd, 0xac, 0x24, 0xab, 0xdc, 0xba,
    ];
    pub(super) const PERIPHERAL_PART: [u8; 12] = [
        0x79, 0x68, 0x57, 0x46, 0x35, 0x24, 0x13, 0x02, 0xbe, 0xba, 0xaf, 0xde,
    ];
    fn receive_plain(backend: &Backend, payload: &[u8]) {
        backend.0.borrow_mut().events.push_back(LinkEvent::Received(
            LinkFrame::new(FrameKind::Control, payload).unwrap(),
        ));
    }
    fn encryption_connection() -> (HciController<Backend>, Backend) {
        let (host, backend) = setup();
        advertise(&host);
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Connected(
                Peer::new([7; 6], true),
                ConnectionParameters::new(24, 0, 72).unwrap(),
            ));
        let mut buf = host.alloc_buf().unwrap();
        let _ = run(host.read(&mut buf)).unwrap();
        (host, backend)
    }
    #[test]
    fn sample_encryption_request_emits_response_and_correct_ltk_request() {
        let (host, backend) = encryption_connection();
        receive_plain(&backend, &ENC_REQ);
        host.service().unwrap();
        let state = backend.0.borrow();
        assert_eq!(
            state.sent[0].1.payload(),
            [&[4][..], &PERIPHERAL_PART].concat()
        );
        drop(state);
        let mut buf = host.alloc_buf().unwrap();
        let bt_hci::ControllerToHostPacket::Event(event) = run(host.read(&mut buf)).unwrap() else {
            panic!("expected LTK request");
        };
        assert_eq!(event.kind, bt_hci::event::EventKind::Le);
        assert_eq!(event.data, [&[5, 1, 0][..], &ENC_REQ[1..11]].concat());
    }

    // Vol 6, Part C exposes the LTK and session key in Bluetooth byte order.
    const LTK: [u8; 16] = [
        0xbf, 0x01, 0xfb, 0x9d, 0x4e, 0xf3, 0xbc, 0x36, 0xd8, 0x74, 0xf5, 0x39, 0x41, 0x38, 0x68,
        0x4c,
    ];
    const SESSION_KEY: [u8; 16] = [
        0x66, 0xc6, 0xc2, 0x27, 0x8e, 0x3b, 0x8e, 0x05, 0x3e, 0x7e, 0xa3, 0x26, 0x52, 0x1b, 0xad,
        0x99,
    ];
    const IV: [u8; 8] = [0x24, 0xab, 0xdc, 0xba, 0xbe, 0xba, 0xaf, 0xde];
    fn ack_last(b: &Backend) {
        let mut state = b.0.borrow_mut();
        let token = state.sent.last().unwrap().0;
        state.events.push_back(LinkEvent::Acknowledged(token));
    }
    fn expect_event(host: &HciController<Backend>, kind: bt_hci::event::EventKind, data: &[u8]) {
        let mut buf = host.alloc_buf().unwrap();
        let bt_hci::ControllerToHostPacket::Event(event) = run(host.read(&mut buf)).unwrap() else {
            panic!("expected event");
        };
        assert_eq!((event.kind, event.data), (kind, data));
    }
    fn expect_idle(host: &HciController<Backend>) {
        let mut buf = host.alloc_buf().unwrap();
        let mut read = pin!(host.read(&mut buf));
        assert!(
            read.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
    }
    fn begin(host: &HciController<Backend>, b: &Backend) {
        receive_plain(b, &ENC_REQ);
        expect_event(
            host,
            bt_hci::event::EventKind::Le,
            &[&[5, 1, 0][..], &ENC_REQ[1..11]].concat(),
        );
    }
    fn start_rx(host: &HciController<Backend>, b: &Backend) {
        begin(host, b);
        assert!(host.command(0x201a, &[&[2, 0][..], &LTK].concat()).is_err());
        assert_eq!(
            host.command(0x201a, &[&[1, 0][..], &LTK].concat())
                .unwrap()
                .as_slice(),
            &[1, 0]
        );
        assert_eq!(b.0.borrow().key, Some((SESSION_KEY, IV)));
        assert!(host.command(0x201b, &[1, 0]).is_err());
        ack_last(b);
        host.service().unwrap();
        assert_eq!(b.0.borrow().sent.last().unwrap().1.payload(), &[5]);
        assert_eq!(
            b.0.borrow().transitions.last(),
            Some(&EncryptionTransition::StartReceive)
        );
    }
    fn receive_verified(b: &Backend, kind: FrameKind, data: &[u8]) {
        b.0.borrow_mut().events.push_back(LinkEvent::Authenticated(
            LinkFrame::new(kind, data).unwrap(),
        ));
    }
    fn finish(host: &HciController<Backend>, b: &Backend, refresh: bool) {
        ack_last(b);
        receive_verified(b, FrameKind::Control, &[6]);
        host.service().unwrap();
        assert_eq!(b.0.borrow().sent.last().unwrap().1.payload(), &[6]);
        assert_eq!(
            b.0.borrow().transitions.last(),
            Some(&EncryptionTransition::StartTransmit)
        );
        expect_idle(host);
        ack_last(b);
        if refresh {
            expect_event(
                host,
                bt_hci::event::EventKind::EncryptionKeyRefreshComplete,
                &[0, 1, 0],
            );
        } else {
            expect_event(
                host,
                bt_hci::event::EventKind::EncryptionChangeV1,
                &[0, 1, 0, 1],
            );
        }
    }
    #[test]
    fn sample_key_matches_and_only_confirmed_encryption_releases_acl() {
        let (host, b) = encryption_connection();
        start_rx(&host, &b);
        let packet = AclPacket::new(
            ConnHandle::new(1),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &[1, 0, 4, 0, 0x0a],
        );
        run(host.write_acl_data(&packet)).unwrap();
        host.service().unwrap();
        assert_eq!(b.0.borrow().sent.len(), 2);
        finish(&host, &b, false);
        assert_eq!(
            b.0.borrow().milestones,
            [
                EncryptionObservation::Request,
                EncryptionObservation::PeerVerified,
                EncryptionObservation::FinalAck,
                EncryptionObservation::EnabledEvent,
            ]
        );
        assert_eq!(b.0.borrow().sent.last().unwrap().1.payload(), packet.data());
        receive_verified(&b, FrameKind::Start, packet.data());
        let mut buf = host.alloc_buf().unwrap();
        assert!(
            matches!(run(host.read(&mut buf)).unwrap(), bt_hci::ControllerToHostPacket::Acl(acl) if acl.data() == packet.data())
        );
        receive_plain(&b, &[2, 0x13]);
        expect_event(
            &host,
            bt_hci::event::EventKind::DisconnectionComplete,
            &[0, 1, 0, 0x3d],
        );
    }
    #[test]
    fn rejects_clear_start_response_and_unexpected_data_during_handshake() {
        for after_start in [false, true] {
            let (host, b) = encryption_connection();
            if after_start {
                start_rx(&host, &b);
                receive_plain(&b, &[6]);
            } else {
                begin(&host, &b);
                b.0.borrow_mut().events.push_back(LinkEvent::Received(
                    LinkFrame::new(FrameKind::Start, &[1, 0, 4, 0, 1]).unwrap(),
                ));
            }
            expect_event(
                &host,
                bt_hci::event::EventKind::DisconnectionComplete,
                &[0, 1, 0, 0x3d],
            );
            assert_eq!(b.0.borrow().stops, 1);
        }
    }
    #[test]
    fn masked_or_missing_keys_produce_a_clear_reject_and_preserve_the_link() {
        for masked in [false, true] {
            let (host, b) = encryption_connection();
            if masked {
                host.command(0x2001, &0_u64.to_le_bytes()).unwrap();
                receive_plain(&b, &ENC_REQ);
                host.service().unwrap();
            } else {
                begin(&host, &b);
                assert_eq!(host.command(0x201b, &[1, 0]).unwrap().as_slice(), &[1, 0]);
            }
            ack_last(&b);
            host.service().unwrap();
            assert_eq!(b.0.borrow().sent.last().unwrap().1.payload(), &[0x0d, 6]);
            ack_last(&b);
            host.service().unwrap();
            expect_idle(&host);
            assert_eq!(b.0.borrow().stops, 0);
            assert!(b.0.borrow().key.is_none());
        }
    }
    #[test]
    fn times_out_waiting_for_the_host_across_native_clock_rollover() {
        let (host, b) = encryption_connection();
        b.0.borrow_mut().clock = 0x0fff_ff00;
        begin(&host, &b);
        b.0.borrow_mut().clock = (0x0fff_ff00 + 128_000) & 0x0fff_ffff;
        expect_event(
            &host,
            bt_hci::event::EventKind::DisconnectionComplete,
            &[0, 1, 0, 0x22],
        );
        assert!(host.command(0x201a, &[&[1, 0][..], &LTK].concat()).is_err());
    }
    #[test]
    fn pause_requires_authenticated_request_and_refresh_before_resuming_acl() {
        let (host, b) = encryption_connection();
        start_rx(&host, &b);
        finish(&host, &b, false);
        receive_verified(&b, FrameKind::Control, &[0x0a]);
        host.service().unwrap();
        assert_eq!(
            b.0.borrow().transitions.last(),
            Some(&EncryptionTransition::PauseReceive)
        );
        ack_last(&b);
        receive_plain(&b, &[0x0b]);
        start_rx(&host, &b);
        assert!(
            b.0.borrow()
                .transitions
                .contains(&EncryptionTransition::PauseTransmit)
        );
        finish(&host, &b, true);
    }
    #[cfg(feature = "external-wake")]
    #[test]
    fn uncertain_radio_observation_stops_and_faults_the_encrypted_link() {
        let (host, b) = encryption_connection();
        start_rx(&host, &b);
        b.0.borrow_mut().poll_error = Some(());
        assert!(host.service().is_err());
        assert_eq!(b.0.borrow().stops, 1);
        assert!(host.command(0x2018, &[]).is_err());
    }

    #[cfg(feature = "external-wake")]
    #[test]
    fn busy_final_reply_does_not_enable_encryption_or_release_acl() {
        let (host, b) = encryption_connection();
        start_rx(&host, &b);
        ack_last(&b);
        b.0.borrow_mut().tx_backpressured = true;
        receive_verified(&b, FrameKind::Control, &[6]);
        expect_idle(&host);
        assert_eq!(
            b.0.borrow().transitions,
            [EncryptionTransition::StartReceive]
        );
        b.0.borrow_mut().tx_backpressured = false;
        host.service().unwrap();
        expect_idle(&host);
        ack_last(&b);
        expect_event(
            &host,
            bt_hci::event::EventKind::EncryptionChangeV1,
            &[0, 1, 0, 1],
        );
    }
    #[cfg(feature = "smp-trace")]
    #[test]
    fn stages_fragmented_smp_records_only_on_radio_admission_and_complete_reception() {
        let (host, b) = encryption_connection();
        let send = |boundary, bytes: &[u8]| {
            let packet = AclPacket::new(
                ConnHandle::new(1),
                boundary,
                AclBroadcastFlag::PointToPoint,
                bytes,
            );
            run(host.write_acl_data(&packet)).unwrap();
        };
        send(AclPacketBoundary::FirstNonFlushable, &[2, 0, 6, 0]);
        host.service().unwrap();
        send(AclPacketBoundary::Continuing, &[0x0b, 0x08]);
        host.service().unwrap();
        assert_eq!(b.0.borrow().smp.len(), 0);
        ack_last(&b);
        host.service().unwrap();
        for (kind, data) in [
            (FrameKind::Start, &[2, 0, 6, 0, 5][..]),
            (FrameKind::Continuation, &[0x03][..]),
        ] {
            b.0.borrow_mut()
                .events
                .push_back(LinkEvent::Received(LinkFrame::new(kind, data).unwrap()));
            host.service().unwrap();
        }
        b.0.borrow_mut()
            .events
            .push_back(LinkEvent::Disconnected(0x13));
        // The DLE host queue owns two RX ACLs. Flush queued HCI data before
        // polling the waiting disconnect.
        for _ in 0..4 {
            let mut buf = host.alloc_buf().unwrap();
            let _ = run(host.read(&mut buf)).unwrap();
        }
        assert_eq!(
            b.0.borrow().smp,
            [
                SmpObservation::Transmitted(SmpCommand {
                    opcode: 0x0b,
                    length: 2,
                    failure: 0
                }),
                SmpObservation::Received(SmpCommand {
                    opcode: 0x05,
                    length: 2,
                    failure: 0x03
                }),
                SmpObservation::Disconnected(0x13),
            ]
        );
    }
}

#[cfg(feature = "central")]
mod central {
    use super::*;
    use bt_hci::{cmd::Error::Hci, param::Error as Status};

    #[derive(Default, Debug)]
    pub(super) struct Initiator {
        pub(super) pending: Option<Initiation>,
    }

    #[derive(Default, Debug)]
    pub(super) struct Scanner {
        pub(super) request: Option<ScanRequest>,
    }

    const CREATE: [u8; 25] = [
        16, 0, 8, 0, 0, 1, 7, 7, 7, 7, 7, 7, 1, 18, 0, 24, 0, 0, 0, 72, 0, 0, 0, 4, 0,
    ];
    const SCAN: [u8; 7] = [1, 16, 0, 8, 0, 1, 0];

    fn scanner() -> (HciController<Backend>, Backend) {
        let (h, b) = initiator();
        b.0.borrow_mut().scanner = Some(Scanner::default());
        h.command(0x2001, &[3, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        h.command(0x200b, &SCAN).unwrap();
        (h, b)
    }

    fn report(rssi: i8) -> LinkEvent {
        LinkEvent::AdvertisingReport(
            ScanReport::new(
                bt_hci::param::LeAdvEventKind::AdvInd,
                Peer::new([7; 6], true),
                AdvertisingData::new(&[2, 1, 6]).unwrap(),
                rssi,
            )
            .unwrap(),
        )
    }

    fn initiator() -> (HciController<Backend>, Backend) {
        let (h, backend) = setup();
        configure(&h);
        backend.0.borrow_mut().initiator = Some(Initiator::default());
        (h, backend)
    }

    fn complete(peer: Peer, interval: u16) -> LinkEvent {
        LinkEvent::CentralConnected(peer, ConnectionParameters::new(interval, 0, 72).unwrap())
    }

    fn le_event(h: &HciController<Backend>) -> Vec<u8> {
        let mut buf = h.alloc_buf().unwrap();
        let bt_hci::ControllerToHostPacket::Event(event) = run(h.read(&mut buf)).unwrap() else {
            panic!("missing HCI LE event")
        };
        assert_eq!(event.kind, bt_hci::event::EventKind::Le);
        event.data.to_vec()
    }

    #[test]
    fn role_handoff_waits_for_scan_stop_and_initiation_cancel_delivery() {
        let uninitialized = HciController::new(Controller::new(
            Backend::default(),
            Version::new(8, 0xffff, 1),
        ));
        assert!(!uninitialized.radio_quiet().unwrap());
        let (h, b) = scanner();
        assert!(h.radio_quiet().unwrap());
        #[cfg(feature = "external-wake")]
        assert_eq!(h.board_work_window_us(2000), 2000);
        h.command(0x200c, &[1, 1]).unwrap();
        b.0.borrow_mut().events.push_back(report(-62));
        h.service().unwrap();
        assert!(!h.radio_quiet().unwrap());
        #[cfg(feature = "external-wake")]
        assert_eq!(h.board_work_window_us(2000), 0);
        h.command(0x200c, &[0, 0]).unwrap();
        assert!(h.radio_quiet().unwrap());

        h.command(0x200d, &CREATE).unwrap();
        assert!(!h.radio_quiet().unwrap());
        #[cfg(feature = "external-wake")]
        assert_eq!(h.board_work_window_us(2000), 0);
        h.command(0x200e, &[]).unwrap();
        assert!(!h.radio_quiet().unwrap());
        #[cfg(feature = "external-wake")]
        assert_eq!(h.board_work_window_us(2000), 0);
        assert_eq!(le_event(&h)[1], 2);
        assert!(h.radio_quiet().unwrap());
        #[cfg(feature = "external-wake")]
        assert_eq!(h.board_work_window_us(2000), 2000);
        h.command(0x200a, &[1]).unwrap();
        assert!(!h.radio_quiet().unwrap());
        h.command(0x200a, &[0]).unwrap();
        assert!(h.radio_quiet().unwrap());
    }

    #[test]
    fn role_handoff_rejects_wrong_role_and_drains_disconnect_before_reporting_idle() {
        let (h, b) = initiator();
        h.command(0x200d, &CREATE).unwrap();
        let peer = Peer::new([7; 6], true);
        b.0.borrow_mut().events.push_back(complete(peer, 24));
        h.service().unwrap();
        assert!(matches!(
            h.retire_link_for_handoff(ConnectionRole::Peripheral),
            Err(HciError::Controller(ControllerError::State))
        ));
        assert!(!h.radio_quiet().unwrap());
        h.retire_link_for_handoff(ConnectionRole::Central).unwrap();
        h.retire_link_for_handoff(ConnectionRole::Central).unwrap();
        assert_eq!(b.0.borrow().stops, 1);
        assert!(!h.radio_quiet().unwrap());
        assert!(matches!(
            h.command(0x200a, &[1]),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert!(matches!(
            h.command(0x200d, &CREATE),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert_eq!(&le_event(&h)[..5], &[1, 0, 1, 0, 0]);
        assert!(!h.radio_quiet().unwrap());
        let mut buf = h.alloc_buf().unwrap();
        let bt_hci::ControllerToHostPacket::Event(end) = run(h.read(&mut buf)).unwrap() else {
            panic!("missing disconnection event");
        };
        assert_eq!(end.kind, bt_hci::event::EventKind::DisconnectionComplete);
        assert_eq!(end.data, &[0, 1, 0, 0x16]);
        assert!(h.radio_quiet().unwrap());
        h.command(0x200a, &[1]).unwrap();
        b.0.borrow_mut().events.push_back(LinkEvent::Connected(
            peer,
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
        assert_eq!(&le_event(&h)[..5], &[1, 0, 2, 0, 1]);
    }

    #[test]
    fn role_handoff_preserves_the_live_link_if_host_backpressure_blocks_retirement() {
        let (h, b) = initiator();
        h.command(0x200d, &CREATE).unwrap();
        b.0.borrow_mut()
            .events
            .push_back(complete(Peer::new([7; 6], true), 24));
        le_event(&h);
        let inbound = LinkEvent::Received(LinkFrame::new(FrameKind::Start, &[0, 0, 4, 0]).unwrap());
        let limit = if cfg!(feature = "data-length") { 2 } else { 16 };
        b.0.borrow_mut()
            .events
            .extend(std::iter::repeat_n(inbound, limit));
        h.service().unwrap();
        h.service().unwrap();
        assert!(matches!(
            h.retire_link_for_handoff(ConnectionRole::Central),
            Err(HciError::Controller(ControllerError::Capacity))
        ));
        assert_eq!(b.0.borrow().stops, 0);

        let mut buf = h.alloc_buf().unwrap();
        assert!(matches!(
            run(h.read(&mut buf)).unwrap(),
            bt_hci::ControllerToHostPacket::Acl(_)
        ));
        h.retire_link_for_handoff(ConnectionRole::Central).unwrap();
        assert!(!h.radio_quiet().unwrap());
        for _ in 1..limit {
            assert!(matches!(
                run(h.read(&mut buf)).unwrap(),
                bt_hci::ControllerToHostPacket::Acl(_)
            ));
        }
        let bt_hci::ControllerToHostPacket::Event(end) = run(h.read(&mut buf)).unwrap() else {
            panic!("missing disconnection event");
        };
        assert_eq!(end.kind, bt_hci::event::EventKind::DisconnectionComplete);
        assert!(h.radio_quiet().unwrap());
    }

    #[test]
    fn direct_initiation_applies_validated_request_and_encodes_central() {
        let (h, b) = initiator();
        h.command(0x200d, &CREATE).unwrap();
        let request = b.0.borrow().initiator.as_ref().unwrap().pending.unwrap();
        assert_eq!(request.local.bytes(), [1, 2, 3, 4, 5, 0xc0]);
        assert_eq!((request.scan_window, request.scan_interval), (8, 16));
        assert_eq!(
            (request.min_interval, request.parameters.interval()),
            (18, 24)
        );
        assert_eq!((request.min_event_length, request.max_event_length), (0, 4));
        assert_eq!(request.peer, Peer::new([7; 6], true));
        for (opcode, params) in [
            (0x200d, CREATE.as_slice()),
            (0x200a, &[1][..]),
            (0x2005, &[3; 6][..]),
        ] {
            assert!(matches!(
                h.command(opcode, params),
                Err(Hci(Status::CMD_DISALLOWED))
            ));
        }
        b.0.borrow_mut()
            .events
            .push_back(complete(request.peer, 22));
        assert_eq!(
            le_event(&h),
            [1, 0, 1, 0, 0, 1, 7, 7, 7, 7, 7, 7, 22, 0, 0, 0, 72, 0, 0]
        );
        assert!(matches!(
            h.command(0x200e, &[]),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
    }

    #[test]
    fn direct_initiation_rejects_unsolicited_wrong_peer_timing_or_role() {
        let peer = Peer::new([7; 6], true);
        for (event, pending) in [
            (complete(peer, 24), false),
            (complete(Peer::new([7; 6], false), 24), true),
            (complete(Peer::new([6; 6], true), 24), true),
            (complete(peer, 25), true),
            (
                LinkEvent::Connected(peer, ConnectionParameters::new(24, 0, 72).unwrap()),
                true,
            ),
        ] {
            let (h, b) = initiator();
            if pending {
                h.command(0x200d, &CREATE).unwrap();
            } else {
                h.command(0x200a, &[1]).unwrap();
            }
            b.0.borrow_mut().events.push_back(event);
            assert!(matches!(
                h.service(),
                Err(HciError::Controller(ControllerError::Protocol))
            ));
            assert!(matches!(
                h.radio_quiet(),
                Err(HciError::Controller(ControllerError::Faulted))
            ));
            assert!(matches!(
                h.service(),
                Err(HciError::Controller(ControllerError::Faulted))
            ));
        }
    }

    #[test]
    fn cancellation_and_radio_failure_end_only_the_outstanding_attempt() {
        let (h, b) = initiator();
        h.command(0x200d, &CREATE).unwrap();
        h.command(0x200e, &[]).unwrap();
        assert!(b.0.borrow().initiator.as_ref().unwrap().pending.is_none());
        assert!(matches!(
            h.command(0x200e, &[]),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert!(matches!(
            h.command(0x200d, &CREATE),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert_eq!(&le_event(&h)[..6], &[1, 2, 0, 0, 0, 0]);
        h.command(0x200d, &CREATE).unwrap();
        // The radio completed first; cancellation must preserve the original event.
        b.0.borrow_mut().initiator.as_mut().unwrap().pending.take();
        b.0.borrow_mut()
            .events
            .push_back(LinkEvent::InitiationFailed(Status::CONN_TIMEOUT));
        assert!(matches!(
            h.command(0x200e, &[]),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert_eq!(&le_event(&h)[..6], &[1, 8, 0, 0, 0, 0]);
        h.command(0x200d, &CREATE).unwrap();
        b.0.borrow_mut()
            .events
            .push_back(complete(Peer::new([7; 6], true), 24));
        assert_eq!(&le_event(&h)[..6], &[1, 0, 1, 0, 0, 1]);
    }

    #[test]
    fn unsupported_radio_and_scan_commands_cannot_report_success() {
        let (h, _) = setup();
        configure(&h);
        assert!(matches!(
            h.command(0x200d, &CREATE),
            Err(Hci(Status::UNSUPPORTED))
        ));
        h.command(0x200b, &SCAN).unwrap();
        assert!(matches!(
            h.command(0x200c, &[1, 0]),
            Err(Hci(Status::UNSUPPORTED))
        ));
        let mut args = CREATE;
        args[4] = 1;
        assert!(matches!(
            h.command(0x200d, &args),
            Err(Hci(Status::UNSUPPORTED))
        ));
        h.command(0x200a, &[1]).unwrap();
    }

    #[test]
    fn active_scan_reports_legacy_payload_and_releases_radio_for_initiation() {
        let (h, b) = scanner();
        h.command(0x200c, &[1, 1]).unwrap();
        let request = b.0.borrow().scanner.as_ref().unwrap().request.unwrap();
        assert_eq!((request.interval, request.window), (16, 8));
        assert!(request.active && request.filter_duplicates);
        assert_eq!(request.local.bytes(), [1, 2, 3, 4, 5, 0xc0]);
        assert!(matches!(
            h.command(0x200d, &CREATE),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        assert!(matches!(
            h.command(0x200a, &[1]),
            Err(Hci(Status::CMD_DISALLOWED))
        ));
        b.0.borrow_mut().events.push_back(report(-62));
        assert_eq!(
            le_event(&h),
            [2, 1, 0, 1, 7, 7, 7, 7, 7, 7, 3, 2, 1, 6, 194]
        );
        h.command(0x200c, &[0, 0]).unwrap();
        assert!(b.0.borrow().scanner.as_ref().unwrap().request.is_none());
        h.command(0x200d, &CREATE).unwrap();
    }

    #[test]
    fn scan_overflow_and_stop_do_not_leak_old_advertisements_into_a_new_scan() {
        let (h, b) = scanner();
        h.command(0x200c, &[1, 0]).unwrap();
        b.0.borrow_mut()
            .events
            .extend((0..12).map(|i| report(-90 + i)));
        h.service().unwrap();
        assert_eq!(le_event(&h).last(), Some(&166));
        h.command(0x200c, &[0, 0]).unwrap();
        h.command(0x200c, &[1, 0]).unwrap();
        b.0.borrow_mut().events.push_back(report(-30));
        assert_eq!(le_event(&h).last(), Some(&226));
    }

    #[test]
    fn rejects_invalid_scan_interval_before_programming_radio() {
        let (h, b) = scanner();
        let mut scan = SCAN;
        scan[3] = 17;
        assert!(matches!(
            h.command(0x200b, &scan),
            Err(Hci(Status::INVALID_HCI_PARAMETERS))
        ));
        assert!(b.0.borrow().scanner.as_ref().unwrap().request.is_none());
        h.command(0x200c, &[1, 0]).unwrap();
        assert_eq!(
            b.0.borrow()
                .scanner
                .as_ref()
                .unwrap()
                .request
                .unwrap()
                .window,
            8
        );
    }

    #[test]
    fn central_does_not_answer_as_an_encrypted_or_phy_capable_peripheral() {
        let (h, b) = initiator();
        #[cfg(feature = "data-length")]
        {
            b.0.borrow_mut().lengths = Some(DataLength::MAX);
        }
        h.command(0x200d, &CREATE).unwrap();
        b.0.borrow_mut()
            .events
            .push_back(complete(Peer::new([7; 6], true), 24));
        let _ = le_event(&h);
        assert!(
            b.0.borrow().sent.is_empty(),
            "no automatic peripheral procedures"
        );
        for (incoming, reply) in [
            (&[0u8; 12][..], &[7, 0][..]),
            (&[0x08; 9][..], &[7, 8][..]),
            (&[3u8; 23][..], &[7, 3][..]),
            (&[0x14; 9][..], &[7, 0x14][..]),
            (&[0x0e; 9][..], &[9, 0, 0, 0, 0, 0, 0, 0, 0][..]),
        ] {
            b.0.borrow_mut().events.push_back(LinkEvent::Received(
                LinkFrame::new(FrameKind::Control, incoming).unwrap(),
            ));
            h.service().unwrap();
            let (token, frame) = b.0.borrow().sent.last().copied().unwrap();
            assert_eq!(frame.payload(), reply);
            b.0.borrow_mut()
                .events
                .push_back(LinkEvent::Acknowledged(token));
        }
    }

    #[test]
    fn create_checks_scan_window_before_starting_hardware() {
        let (h, _) = setup();
        configure(&h);
        let mut args = CREATE;
        args[2] = 17;
        assert!(matches!(
            h.command(0x200d, &args),
            Err(Hci(Status::INVALID_HCI_PARAMETERS))
        ));
    }

    #[test]
    fn legacy_connection_complete_keeps_the_peripheral_role() {
        let (h, b) = setup();
        advertise(&h);
        b.0.borrow_mut().events.push_back(LinkEvent::Connected(
            Peer::new([7; 6], true),
            ConnectionParameters::new(24, 0, 72).unwrap(),
        ));
        assert_eq!(&le_event(&h)[..6], &[1, 0, 1, 0, 1, 1]);
    }
}

#[cfg(feature = "att-write-receipt")]
mod write_receipt {
    use super::*;

    const WRITE_RESPONSE: &[u8] = &[1, 0, 4, 0, 0x13];
    const WRITE_ERROR: &[u8] = &[5, 0, 4, 0, 0x01, 0x12, 0x34, 0x12, 0x0e];

    fn connect(h: &HciController<Backend>, backend: &Backend) {
        advertise(h);
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Connected(
                Peer::new([7; 6], true),
                ConnectionParameters::new(24, 0, 72).unwrap(),
            ));
        h.service().unwrap();
        let mut buf = h.alloc_buf().unwrap();
        run(h.read(&mut buf)).unwrap();
    }

    fn send(h: &HciController<Backend>, handle: u16, bytes: &[u8]) {
        run(h.write_acl_data(&AclPacket::new(
            ConnHandle::new(handle),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            bytes,
        )))
        .unwrap();
    }

    fn ack(h: &HciController<Backend>, backend: &Backend, token: u32) {
        backend
            .0
            .borrow_mut()
            .events
            .push_back(LinkEvent::Acknowledged(token));
        h.service().unwrap();
    }

    fn last_token(backend: &Backend) -> u32 {
        backend.0.borrow().sent.last().unwrap().0
    }

    #[test]
    fn receipt_waits_for_the_exact_fixed_cid_reply_and_its_final_ack() {
        let (h, backend) = setup();
        connect(&h, &backend);

        // This packet already occupies a Host credit before the receipt is armed.
        send(&h, 1, &[1, 0, 4, 0, 0x0b]);
        h.service().unwrap();
        let ahead = last_token(&backend);
        let mut receipt = h.arm_att_write_receipt(1, AttWriteReply::Accepted).unwrap();
        assert!(matches!(
            h.arm_att_write_receipt(1, AttWriteReply::Accepted),
            Err(HciError::Busy)
        ));
        let mut wait = pin!(receipt.wait());
        let mut cx = Context::from_waker(Waker::noop());
        assert!(wait.as_mut().poll(&mut cx).is_pending());

        // Matching bytes on a different L2CAP CID, and a Notify on ATT, do not count.
        ack(&h, &backend, ahead);
        send(&h, 1, &[1, 0, 5, 0, 0x13]);
        h.service().unwrap();
        ack(&h, &backend, last_token(&backend));
        send(&h, 1, &[3, 0, 4, 0, 0x1b, 1, 0]);
        h.service().unwrap();
        let notify = last_token(&backend);
        assert!(wait.as_mut().poll(&mut cx).is_pending());

        backend.0.borrow_mut().acl_fragment_limit = Some(4);
        send(&h, 1, WRITE_RESPONSE);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        ack(&h, &backend, notify);
        let first = last_token(&backend);
        assert_ne!(first, notify);
        assert_eq!(
            backend.0.borrow().sent.last().unwrap().1.payload(),
            &[1, 0, 4, 0]
        );
        ack(&h, &backend, first);
        let last = last_token(&backend);
        assert_eq!(backend.0.borrow().sent.last().unwrap().1.payload(), &[0x13]);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        ack(&h, &backend, first); // A late duplicate fragment ACK cannot complete it.
        ack(&h, &backend, last + 1); // An unmatched future token cannot complete it.
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        // Still succeeds with a following unacknowledged Host packet in flight.
        send(&h, 1, &[3, 0, 4, 0, 0x1b, 1, 0]);
        ack(&h, &backend, last);
        assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        assert_ne!(last_token(&backend), last);
    }

    #[test]
    fn receipt_rejects_wrong_error_handle_and_duplicate_reply() {
        let (h, backend) = setup();
        connect(&h, &backend);
        let mut receipt = h
            .arm_att_write_receipt(1, AttWriteReply::Rejected { handle: 0x1235 })
            .unwrap();
        send(&h, 1, WRITE_ERROR);
        assert!(matches!(run(receipt.wait()), Err(HciError::InvalidPacket)));
        drop(receipt);
        assert!(h.arm_att_write_receipt(1, AttWriteReply::Accepted).is_err());

        run(Reset::new().exec(&h)).unwrap();
        connect(&h, &backend);
        let mut receipt = h
            .arm_att_write_receipt(2, AttWriteReply::Rejected { handle: 0x1234 })
            .unwrap();
        send(&h, 2, WRITE_ERROR);
        send(&h, 2, WRITE_ERROR);
        h.service().unwrap();
        ack(&h, &backend, last_token(&backend));
        assert!(matches!(run(receipt.wait()), Err(HciError::InvalidPacket)));
    }

    #[test]
    fn cancelling_before_hci_admission_blocks_rearm_on_the_same_link() {
        let (h, backend) = setup();
        connect(&h, &backend);
        let receipt = h.arm_att_write_receipt(1, AttWriteReply::Accepted).unwrap();
        drop(receipt);
        assert!(matches!(
            h.arm_att_write_receipt(1, AttWriteReply::Accepted),
            Err(HciError::Busy)
        ));
        // A late Host reply may still arrive, but cannot be claimed as a new one.
        send(&h, 1, WRITE_RESPONSE);
        h.service().unwrap();
        ack(&h, &backend, last_token(&backend));
        assert!(h.arm_att_write_receipt(1, AttWriteReply::Accepted).is_err());
    }

    #[test]
    fn receipt_is_invalid_after_reset_and_ignores_old_ll_token_on_next_link() {
        let (h, backend) = setup();
        connect(&h, &backend);
        let mut old = h.arm_att_write_receipt(1, AttWriteReply::Accepted).unwrap();
        send(&h, 1, WRITE_RESPONSE);
        h.service().unwrap();
        let stale = last_token(&backend);
        run(Reset::new().exec(&h)).unwrap();
        assert!(run(old.wait()).is_err());

        connect(&h, &backend);
        let mut current = h
            .arm_att_write_receipt(2, AttWriteReply::Rejected { handle: 0x1234 })
            .unwrap();
        drop(old);
        send(&h, 2, WRITE_ERROR);
        h.service().unwrap();
        let expected = last_token(&backend);
        let mut wait = pin!(current.wait());
        let mut cx = Context::from_waker(Waker::noop());
        ack(&h, &backend, stale);
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        ack(&h, &backend, expected);
        assert!(matches!(wait.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
    }
}
