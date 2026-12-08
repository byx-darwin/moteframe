//! Dedicated SRAM GATT Client qualification on the single-owner DP radio.
#[cfg(feature = "ble-gatt-client")]
use super::{Diagnostics, REPORT};
use super::{Input, Report, TrialRequest};
#[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
use crate::local_maintenance::{CentralGatt, GattPort};
use ble_controller::{
    Advertisement, ConnectionParameters, FrameKind, Initiation, LinkBackend, LinkEvent, LinkFrame,
    OwnedQueue, Peer, TxAdmission,
};
#[cfg(feature = "ble-gatt-client")]
use ble_controller::{Controller, HciController, RandomAddress, Version};
use ble_host_trouble::{
    HostPacketPool,
    central_probe::{EchoCheck, GattEchoProfile},
    host::prelude::{
        Address, ConnectConfig, ConnectionEvent, RequestedConnParams, ScanConfig, Stack,
    },
};
#[cfg(feature = "ble-gatt-client")]
use ble_host_trouble::{Resources, build, poll_host_runners};
use bt_hci::param::{AddrKind, Error as Status};
use core::{
    fmt,
    num::NonZeroU16,
    sync::atomic::{AtomicU8, AtomicU32, Ordering},
};
#[cfg(feature = "ble-gatt-client")]
use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};
use embassy_time::{Duration, with_timeout};
use fr8029dp_chip::radio::{
    RadioProfile,
    central_probe::{LinkReceive, LinkSession, open_link},
};

#[cfg(feature = "ble-gatt-client")]
use super::super::gatt_time as time;

const LOCAL: [u8; 6] = super::super::LOCAL_ADDRESS;
const ECHO: GattEchoProfile = GattEchoProfile::new(
    super::super::MAC_SERVICE,
    0x2f80_29d3_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes(),
);
// Retain the sequence across links and reject replies from an earlier attempt.
static ECHO_SEQUENCE: AtomicU8 = AtomicU8::new(0);
const SUPERVISION_10_MS: u16 = 500;
const INTERVAL_1_25_MS: u16 = 24;
#[cfg(any(feature = "ble-gatt-client", feature = "ble-gatt-dual"))]
const CANCELLED: u32 = 27;
const CONTROLLER: u32 = 32;
const CONNECT: u32 = 33;
const GATT: u32 = 34;
const DISCONNECT: u32 = 35;
#[cfg(feature = "ble-gatt-client")]
const CLOCK: u32 = 36;
const CAPACITY: u32 = 37;
const UNSUPPORTED: u32 = 38;
const PEER_TERMINATED: u32 = 39;
#[cfg(feature = "ble-gatt-client")]
const MAX_FROZEN_POLLS: u16 = 4096;

#[unsafe(no_mangle)]
static fr29dp_gatt_phase: AtomicU32 = AtomicU32::new(0);

pub(in crate::ble_scan) fn clear_phase() {
    fr29dp_gatt_phase.store(0, Ordering::Relaxed);
}

pub(in crate::ble_scan) struct Radio<'a> {
    profile: &'a RadioProfile,
    diag: &'a Report<'a>,
    request: Option<TrialRequest>,
    delay: NonZeroU16,
    peer: Peer,
    pending: Option<ConnectionParameters>,
    session: Option<LinkSession<'a, Report<'a>>>,
    // Each completed event can publish at most six RX records, an ACK and
    // the connection completion. Drain them before servicing another slot.
    events: OwnedQueue<LinkEvent, 8>,
}

impl<'a> Radio<'a> {
    pub(in crate::ble_scan) fn new(
        input: Input,
        profile: &'a RadioProfile,
        diag: &'a Report<'a>,
    ) -> Self {
        Self {
            profile,
            diag,
            request: Some(input.request),
            delay: input.delay,
            peer: Peer::new(input.peer, input.random),
            pending: None,
            session: None,
            events: OwnedQueue::new(),
        }
    }
}

pub(in crate::ble_scan) fn peer(input: &Input) -> Address {
    let kind = if input.random {
        AddrKind::RANDOM
    } else {
        AddrKind::PUBLIC
    };
    Address::new(kind, bt_hci::param::BdAddr::new(input.peer))
}

impl fmt::Debug for Radio<'_> {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format.debug_struct("Radio").finish_non_exhaustive()
    }
}

impl LinkBackend for Radio<'_> {
    type Error = u32;

    fn work_window_us(&mut self) -> u32 {
        if !self.events.is_empty() {
            return 0;
        }
        self.session.as_ref().map_or(0, LinkSession::work_window_us)
    }

    fn reset(&mut self) -> Result<(), u32> {
        self.stop()
    }

    fn advertise(&mut self, _: &Advertisement) -> Result<(), u32> {
        Err(UNSUPPORTED)
    }

    fn initiate(&mut self, command: &Initiation) -> Result<bool, u32> {
        if self.pending.is_some()
            || self.session.is_some()
            || self.request.is_none()
            || command.peer != self.peer
            || command.local.bytes() != LOCAL
            || command.scan_interval != 40
            || command.scan_window != 20
            || command.parameters.interval() != INTERVAL_1_25_MS
            || command.parameters.latency() != 0
            || command.parameters.timeout() != SUPERVISION_10_MS
            || command.min_event_length > 1
            || command.max_event_length == 1
        {
            return Ok(false);
        }
        self.pending = Some(command.parameters);
        Ok(true)
    }

    fn cancel_initiation(&mut self) -> Result<bool, u32> {
        if self.session.as_ref().is_some_and(LinkSession::connected) {
            // Do not withdraw a completion already observed in packet RAM.
            return Ok(false);
        }
        let cancelled = self.pending.is_some() || self.session.is_some();
        if cancelled {
            self.stop()?;
        }
        Ok(cancelled)
    }

    fn stop(&mut self) -> Result<(), u32> {
        self.pending = None;
        self.events.clear();
        if self.session.take().is_some() {
            super::super::recover(self.profile)?;
        }
        Ok(())
    }

    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, u32> {
        let Some(session) = &mut self.session else {
            return Ok(TxAdmission::Busy);
        };
        session
            .try_transmit(token, frame.as_pdu()[0], frame.payload())
            .map(|accepted| {
                if accepted {
                    TxAdmission::Committed
                } else {
                    TxAdmission::Busy
                }
            })
    }

    fn poll(&mut self) -> Result<Option<LinkEvent>, u32> {
        if let Some(event) = self.events.pop() {
            return Ok(Some(event));
        }
        let Some(parameters) = self.pending else {
            return Ok(None);
        };
        if self.session.is_none() {
            let request = self.request.take().ok_or(CONTROLLER)?;
            // SAFETY: The diagnostic owns the board radio from initialization
            // through cleanup. Each debugger-provisioned request is used once.
            match unsafe { open_link(&request, self.delay, self.diag) } {
                Ok(session) => self.session = Some(session),
                Err(24 | 25) => {
                    self.pending = None;
                    super::super::recover(self.profile)?;
                    return Ok(Some(LinkEvent::InitiationFailed(
                        Status::CONN_FAILED_SYNCHRONIZATION_TIMEOUT,
                    )));
                }
                #[cfg(feature = "ble-gatt-dual")]
                Err(CANCELLED) if super::super::dual::cancel_central_open() => {
                    self.pending = None;
                    super::super::recover(self.profile)?;
                    return Ok(Some(LinkEvent::InitiationFailed(
                        Status::UNKNOWN_CONN_IDENTIFIER,
                    )));
                }
                Err(code) => return Err(code),
            }
        }
        let Some(session) = &mut self.session else {
            return Err(CONTROLLER);
        };
        let mut overflow = false;
        let result = session.poll(|event| {
            let event = match event {
                LinkReceive::Connected => LinkEvent::CentralConnected(self.peer, parameters),
                LinkReceive::Acknowledged(token) => LinkEvent::Acknowledged(token),
                LinkReceive::Received(rx) => {
                    let kind = match rx.kind {
                        1 => FrameKind::Continuation,
                        2 => FrameKind::Start,
                        _ => FrameKind::Control,
                    };
                    let Ok(frame) = LinkFrame::new(kind, rx.bytes) else {
                        overflow = true;
                        return;
                    };
                    LinkEvent::Received(frame)
                }
            };
            overflow |= self.events.push(event).is_err();
        });
        if overflow {
            return Err(CAPACITY);
        }
        if matches!(result, Err(26)) {
            self.stop()?;
            return Ok(Some(LinkEvent::InitiationFailed(
                Status::CONN_FAILED_SYNCHRONIZATION_TIMEOUT,
            )));
        }
        result?;
        Ok(self.events.pop())
    }

    fn connection_update(&mut self, _: &[u8]) -> Result<(), u32> {
        Err(UNSUPPORTED)
    }

    fn channel_map(&mut self, _: &[u8]) -> Result<(), u32> {
        Err(UNSUPPORTED)
    }
}

#[inline(never)]
#[cfg(feature = "ble-gatt-client")]
pub(super) fn run(input: Input, profile: &RadioProfile, check: EchoCheck) -> Result<(), u32> {
    time::start().ok_or(CLOCK)?;
    let result = drive(input, profile, check);
    time::stop();
    result
}

#[inline(never)]
#[cfg(feature = "ble-gatt-client")]
fn drive(input: Input, profile: &RadioProfile, check: EchoCheck) -> Result<(), u32> {
    let peer = peer(&input);
    let radio = Radio::new(input, profile, &REPORT);
    let hci =
        HciController::new_with_external_wake(Controller::new(radio, Version::new(8, 0xffff, 1)));
    let mut pool = Resources::new();
    let stack = build(
        hci.borrowed(),
        &mut pool,
        RandomAddress::new(LOCAL).map_err(|_| CONTROLLER)?,
    );
    let (mut rx, mut controller, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run());
    let mut controller = pin!(controller.run());
    let mut tx = pin!(tx.run());
    let mut application = pin!(exchange(
        &stack,
        peer,
        check,
        #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
        None,
    ));
    let mut ctx = Context::from_waker(Waker::noop());
    let mut previous_time = 0;
    let mut frozen_polls = 0;
    #[cfg(feature = "ble-service-timing")]
    let mut timing = time::timing::Window::start();
    loop {
        if REPORT.should_cancel() {
            return Err(CANCELLED);
        }
        let now = time::wake_due();
        if now == previous_time {
            frozen_polls += 1;
            if frozen_polls == MAX_FROZEN_POLLS {
                #[cfg(feature = "ble-service-timing")]
                timing.invalidate();
                return Err(CLOCK);
            }
        } else {
            frozen_polls = 0;
            previous_time = now;
        }
        #[cfg(feature = "ble-service-timing")]
        timing.poll(now);
        hci.service().map_err(controller_error)?;
        if let Poll::Ready(result) =
            poll_host_runners(rx.as_mut(), tx.as_mut(), controller.as_mut(), &mut ctx)
        {
            return result.map_err(|_| CONTROLLER);
        }
        if let Poll::Ready(result) = application.as_mut().poll(&mut ctx) {
            return result;
        }
    }
}

#[inline(never)]
pub(in crate::ble_scan) async fn exchange<C: ble_host_trouble::host::Controller>(
    stack: &Stack<'_, C, HostPacketPool>,
    peer: Address,
    check: EchoCheck,
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))] product: Option<(
        CentralGatt,
        &GattPort,
    )>,
) -> Result<(), u32> {
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    let session = product
        .map(|(profile, port)| {
            port.start()
                .map(|session| (profile, session))
                .ok_or(CONTROLLER)
        })
        .transpose()?;
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    let connect_timeout = session
        .as_ref()
        .map_or(Duration::from_secs(4), |(profile, _)| {
            Duration::from_millis(u64::from(profile.connect_ms.get()))
        });
    #[cfg(not(all(feature = "ble-ab-ota", feature = "ble-gatt-dual")))]
    let connect_timeout = Duration::from_secs(4);
    let mut central = stack.central();
    let peers = [peer];
    let config = ConnectConfig {
        scan_config: ScanConfig {
            active: false,
            filter_accept_list: &peers,
            interval: Duration::from_millis(25),
            window: Duration::from_micros(12_500),
            ..ScanConfig::default()
        },
        connect_params: RequestedConnParams {
            min_connection_interval: Duration::from_millis(30),
            max_connection_interval: Duration::from_millis(30),
            max_latency: 0,
            min_event_length: Duration::from_ticks(0),
            max_event_length: Duration::from_millis(2),
            supervision_timeout: Duration::from_secs(5),
        },
    };
    fr29dp_gatt_phase.store(1, Ordering::Relaxed);
    let link = with_timeout(connect_timeout, central.connect(&config))
        .await
        .map_err(|_| CONNECT)?
        .map_err(|_| CONNECT)?;
    fr29dp_gatt_phase.store(2, Ordering::Relaxed);
    let echo = async {
        let sequence = ECHO_SEQUENCE
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        with_timeout(
            Duration::from_secs(5),
            ECHO.exchange_with(stack, &link, sequence, check),
        )
        .await
        .map_err(|_| GATT)
        .and_then(|result| result.map_err(|_| GATT))
    };
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    let result = if let Some((profile, session)) = session.as_ref() {
        super::gatt_product::serve(stack, &link, *profile, session).await
    } else {
        echo.await
    };
    #[cfg(not(all(feature = "ble-ab-ota", feature = "ble-gatt-dual")))]
    let result = echo.await;
    #[cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]
    drop(session);
    if result.is_ok() {
        fr29dp_gatt_phase.store(3, Ordering::Relaxed);
    }
    link.disconnect();
    let reason = with_timeout(Duration::from_secs(2), async {
        loop {
            if let ConnectionEvent::Disconnected { reason } = link.next().await {
                break reason;
            }
        }
    })
    .await
    .map_err(|_| DISCONNECT)?;
    result?;
    if reason != Status::CONN_TERMINATED_BY_LOCAL_HOST.to_status() {
        return Err(PEER_TERMINATED);
    }
    fr29dp_gatt_phase.store(4, Ordering::Relaxed);
    Ok(())
}

#[cfg(feature = "ble-gatt-client")]
fn controller_error(error: ble_controller::HciError<u32>) -> u32 {
    use ble_controller::{ControllerError, HciError};
    match error {
        HciError::Controller(ControllerError::Backend(code)) => code,
        _ => CONTROLLER,
    }
}
