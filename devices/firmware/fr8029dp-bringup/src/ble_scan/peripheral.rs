//! Connectable DP SRAM diagnostic using the short-packet Peripheral backend.
#[cfg(feature = "ble-gatt-peripheral")]
use super::gatt_time as time;
#[cfg(feature = "ble-ab-ota")]
use super::ota;
#[cfg(feature = "ble-service-timing")]
use crate::echo_receipt::EchoTag;
#[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-ab-ota"))]
use ble_controller::HciController;
use ble_controller::HciControllerRef;
use ble_controller::{
    Advertisement as RadioAdvertisement, ConnectionParameters, FrameKind, LinkBackend, LinkEvent,
    LinkFrame, OwnedQueue, Peer, TxAdmission,
};
#[cfg(feature = "ble-gatt-peripheral")]
use ble_controller::{Controller, ControllerError, HciError, RandomAddress, Version};
use ble_host_trouble::{
    HostPacketPool,
    host::prelude::{
        Advertisement, AdvertisementParameters, AttErrorCode, AttributeServer, AttributeTable,
        CharacteristicProp, Error, GattConnectionEvent, GattEvent, Service, Stack,
    },
};
#[cfg(feature = "ble-gatt-peripheral")]
use ble_host_trouble::{Resources, build, poll_host_runners};
#[cfg(all(feature = "ble-gatt-peripheral", feature = "ble-ab-ota"))]
use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(feature = "ble-gatt-peripheral")]
use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
#[cfg(all(feature = "ble-gatt-peripheral", not(feature = "ble-ab-ota")))]
use embassy_time::Instant;
use fr8029dp_chip::radio::peripheral::{Event, Parameters, Peripheral};

#[cfg(feature = "ble-gatt-peripheral")]
pub(super) const COMMAND: u32 = u32::from_le_bytes(*b"GTP1");
#[cfg(feature = "ble-gatt-peripheral")]
const STOP: u32 = u32::from_le_bytes(*b"STOP");
#[cfg(feature = "ble-gatt-peripheral")]
const ADDRESS: [u8; 6] = super::radio_address([0xcf, 0x1f, 0x86, 0xe2, 0xc4, 0xc0]);
#[cfg(not(feature = "ble-ab-ota"))]
const NAME: &[u8; 8] = b"FR29DP-P";
const SERVICE: [u8; 16] = 0x2f80_29d0_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
const VALUE: [u8; 16] = 0x2f80_29d1_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
const ADVERTISING: [u8; 21] = {
    #[cfg(not(feature = "ble-ab-ota"))]
    let advertised = SERVICE;
    #[cfg(feature = "ble-ab-ota")]
    let advertised = crate::ab_ota::wire::SERVICE;
    let mut bytes = [0; 21];
    bytes[0] = 2;
    bytes[1] = 1;
    bytes[2] = 6;
    bytes[3] = 17;
    bytes[4] = 7;
    let mut index = 0;
    while index < advertised.len() {
        bytes[5 + index] = advertised[index];
        index += 1;
    }
    bytes
};
#[cfg(not(feature = "ble-ab-ota"))]
const RESPONSE: [u8; 10] = [9, 0x09, b'F', b'R', b'2', b'9', b'D', b'P', b'-', b'P'];
#[cfg(feature = "ble-ab-ota")]
use ota::{NAME, RESPONSE};
const MAX_VALUE: usize = 20;

const RADIO_QUEUE: u32 = 37;
#[cfg(feature = "ble-gatt-peripheral")]
const HOST: u32 = 32;
#[cfg(feature = "ble-gatt-peripheral")]
const CLOCK: u32 = 36;
#[cfg(all(feature = "ble-gatt-peripheral", not(feature = "ble-ab-ota")))]
const NO_ROUND: u32 = 40;

#[cfg(feature = "ble-gatt-peripheral")]
#[unsafe(no_mangle)]
static fr29dp_peripheral_status: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "ble-gatt-peripheral")]
#[unsafe(no_mangle)]
static fr29dp_peripheral_command: AtomicU32 = AtomicU32::new(0);
// Advertisements started by Host, accepted connections, committed writes,
// acknowledged notifications, and disconnections.
#[unsafe(no_mangle)]
static fr29dp_peripheral_observations: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];
#[cfg(feature = "ble-service-timing")]
#[unsafe(no_mangle)]
static fr29dp_peripheral_echo_receipt: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

#[derive(Clone, Copy, Debug)]
struct Notification {
    token: u32,
    #[cfg(feature = "ble-service-timing")]
    echo: Option<EchoTag>,
}

#[derive(Debug)]
pub(super) struct Radio {
    owner: Peripheral,
    events: OwnedQueue<LinkEvent, 9>,
    notification: Option<Notification>,
}

impl Radio {
    /// Requires an initialized idle baseband owned exclusively by the caller.
    pub(super) unsafe fn new(timing: u32) -> Self {
        Self {
            // SAFETY: The caller transfers the current baseband ownership.
            owner: unsafe { Peripheral::new(timing) },
            events: OwnedQueue::new(),
            notification: None,
        }
    }
}

impl LinkBackend for Radio {
    type Error = u32;

    fn work_window_us(&mut self) -> u32 {
        self.owner.work_window_us()
    }

    fn advertising_work_window_us(&mut self) -> u32 {
        if !self.events.is_empty() {
            return 0;
        }
        self.owner.advertising_work_window_us()
    }

    fn reset(&mut self) -> Result<(), u32> {
        self.stop()
    }

    fn advertise(&mut self, config: &RadioAdvertisement) -> Result<(), u32> {
        if config.parameters.channels() != 7 {
            return Err(20);
        }
        self.owner.advertise(
            config.address.bytes(),
            config.data.as_slice(),
            config.scan_response.as_slice(),
            config.parameters.min_interval(),
        )
    }

    fn stop(&mut self) -> Result<(), u32> {
        self.owner.stop()?;
        self.events.clear();
        self.notification = None;
        Ok(())
    }

    fn poll(&mut self) -> Result<Option<LinkEvent>, u32> {
        if let Some(event) = self.events.pop() {
            return Ok(Some(event));
        }
        let mut invalid = false;
        self.owner.poll(|event| {
            let event = match event {
                Event::Connected {
                    address,
                    random,
                    parameters,
                } => {
                    let Some(timing) = connection_parameters(parameters) else {
                        invalid = true;
                        return;
                    };
                    LinkEvent::Connected(Peer::new(address, random), timing)
                }
                Event::Acknowledged(token) => {
                    if let Some(notification) = self.notification
                        && notification.token == token
                    {
                        fr29dp_peripheral_observations[3].fetch_add(1, Ordering::Relaxed);
                        #[cfg(feature = "ble-service-timing")]
                        if let Some(echo) = notification.echo {
                            let words = &fr29dp_peripheral_echo_receipt;
                            let prior = core::array::from_fn(|i| words[i].load(Ordering::Relaxed));
                            for (word, value) in words.iter().zip(echo.acknowledge(prior)) {
                                word.store(value, Ordering::Relaxed);
                            }
                        }
                        self.notification = None;
                    }
                    LinkEvent::Acknowledged(token)
                }
                Event::Received { kind, bytes } => {
                    let kind = match kind {
                        1 => FrameKind::Continuation,
                        2 => FrameKind::Start,
                        _ => FrameKind::Control,
                    };
                    let Ok(frame) = LinkFrame::new(kind, bytes) else {
                        invalid = true;
                        return;
                    };
                    LinkEvent::Received(frame)
                }
                Event::Updated(parameters) => {
                    let Some(timing) = connection_parameters(parameters) else {
                        invalid = true;
                        return;
                    };
                    LinkEvent::ParametersUpdated(timing)
                }
                Event::Disconnected(reason) => LinkEvent::Disconnected(reason),
            };
            invalid |= self.events.push(event).is_err();
        })?;
        if invalid {
            return Err(RADIO_QUEUE);
        }
        Ok(self.events.pop())
    }

    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, u32> {
        if self
            .owner
            .transmit(token, frame.as_pdu()[0], frame.payload())?
        {
            // ATT MTU 23 fits in one short ACL frame, including the L2CAP header.
            if frame.kind() == FrameKind::Start && frame.payload().get(2..5) == Some(&[4, 0, 0x1b])
            {
                self.notification = Some(Notification {
                    token,
                    #[cfg(feature = "ble-service-timing")]
                    echo: frame.payload().get(7..).and_then(EchoTag::read),
                });
            }
            Ok(TxAdmission::Committed)
        } else {
            Ok(TxAdmission::Busy)
        }
    }

    fn connection_update(&mut self, bytes: &[u8]) -> Result<(), u32> {
        self.owner.connection_update(bytes)
    }

    fn channel_map(&mut self, bytes: &[u8]) -> Result<(), u32> {
        self.owner.channel_map(bytes)
    }
}

fn connection_parameters(p: Parameters) -> Option<ConnectionParameters> {
    ConnectionParameters::new(p.interval, p.latency, p.timeout).ok()
}

pub(super) fn clear_observations() {
    #[cfg(feature = "ble-service-timing")]
    for word in &fr29dp_peripheral_echo_receipt {
        word.store(0, Ordering::Relaxed);
    }
    for counter in &fr29dp_peripheral_observations {
        counter.store(0, Ordering::Relaxed);
    }
}

#[cfg(feature = "ble-gatt-peripheral")]
use crate::board_work::{BoardWork, WorkWindow};

#[cfg(feature = "ble-gatt-peripheral")]
pub(super) fn service(board: &mut impl BoardWork) {
    clear_observations();
    fr29dp_peripheral_status.store(1, Ordering::Release);
    let result = qualify(board);
    fr29dp_peripheral_command.store(0, Ordering::Release);
    fr29dp_peripheral_status.store(result.map_or_else(|error| error, |()| 6), Ordering::Release);
}

#[cfg(feature = "ble-gatt-peripheral")]
fn qualify(board: &mut impl BoardWork) -> Result<(), u32> {
    if super::recovery_failed() {
        return Err(16);
    }
    let profile = super::unit_profile()?;
    time::start().ok_or(CLOCK)?;
    if let Err(error) = super::initialize(&profile) {
        time::stop();
        return Err(error);
    }
    #[cfg(feature = "ble-ab-ota")]
    let restart = Cell::new(false);
    // SAFETY: The diagnostic owns this qualified, idle radio until the shared cleanup.
    let result = drive(
        unsafe { Radio::new(profile.event_timing()) },
        board,
        #[cfg(feature = "ble-ab-ota")]
        &restart,
    );
    time::stop();
    // Reset even on Host failure or debugger cancellation before another trial.
    super::recover(&profile)?;
    #[cfg(feature = "ble-ab-ota")]
    if restart.get() {
        ota::reset_to_supervisor();
    }
    result
}

#[inline(never)]
#[cfg(feature = "ble-gatt-peripheral")]
fn drive(
    radio: Radio,
    board: &mut impl BoardWork,
    #[cfg(feature = "ble-ab-ota")] restart: &Cell<bool>,
) -> Result<(), u32> {
    #[cfg(feature = "ble-ab-ota")]
    let (key, flash) = (ota::release_key()?, ota::MaintenanceFlash::claim()?);
    #[cfg(feature = "ble-ab-ota")]
    let mut media = flash.view();
    #[cfg(feature = "ble-ab-ota")]
    let ota = ota::open(&mut media, &key, restart, || board.check_trial())?;
    let hci =
        HciController::new_with_external_wake(Controller::new(radio, Version::new(8, 0xffff, 1)));
    let mut resources = Resources::new();
    let stack = build(
        hci.borrowed(),
        &mut resources,
        RandomAddress::new(ADDRESS).map_err(|_| HOST)?,
    );
    let (mut rx, mut controller, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run());
    let mut controller = pin!(controller.run());
    let mut tx = pin!(async {
        loop {
            let result = tx.run().await;
            if !cfg!(feature = "ble-ab-ota")
                || !matches!(
                    result,
                    Err(ble_host_trouble::host::prelude::BleHostError::Controller(
                        HciError::Controller(ControllerError::State)
                    ))
                )
            {
                return result;
            }
        }
    });
    let mut application = pin!(serve(
        &stack,
        #[cfg(feature = "ble-ab-ota")]
        &hci,
        #[cfg(feature = "ble-ab-ota")]
        &ota,
    ));
    #[cfg(not(feature = "ble-ab-ota"))]
    let deadline = Instant::now().as_micros().saturating_add(30_000_000);
    let mut cx = Context::from_waker(Waker::noop());
    let mut last = 0;
    let mut frozen = 0;
    #[cfg(feature = "ble-service-timing")]
    let mut timing = time::timing::Window::start();
    loop {
        let now = time::wake_due();
        let stop = fr29dp_peripheral_command.load(Ordering::Acquire) == STOP;
        #[cfg(feature = "ble-ab-ota")]
        if stop && ota.can_leave() {
            return Ok(());
        }
        #[cfg(not(feature = "ble-ab-ota"))]
        if stop || now >= deadline {
            return if fr29dp_peripheral_observations[3].load(Ordering::Relaxed) == 0 {
                Err(NO_ROUND)
            } else {
                Ok(())
            };
        }
        if now == last {
            frozen += 1;
            if frozen == 4096 {
                #[cfg(feature = "ble-service-timing")]
                timing.invalidate();
                return Err(CLOCK);
            }
        } else {
            last = now;
            frozen = 0;
        }
        #[cfg(feature = "ble-service-timing")]
        timing.poll(now);
        hci.service().map_err(|error| match error {
            HciError::Controller(ControllerError::Backend(code)) => code,
            _ => HOST,
        })?;
        if let Poll::Ready(result) =
            poll_host_runners(rx.as_mut(), tx.as_mut(), controller.as_mut(), &mut cx)
        {
            return result.map_err(|_| HOST);
        }
        #[cfg(feature = "ble-ab-ota")]
        ota.service_abort(&hci);
        if let Poll::Ready(result) = application.as_mut().poll(&mut cx) {
            return result.map_err(|_| HOST);
        }
        let stable = !stop;
        #[cfg(feature = "ble-ab-ota")]
        let stable = stable && ota.can_leave();
        WorkWindow::offer(
            stable,
            &|| hci.board_work_window_us(super::IDLE_BOARD_WORK_US),
            |window| board.step(window.with_time(now)),
        );
    }
}

#[inline(never)]
pub(super) async fn serve<B: LinkBackend>(
    stack: &Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    #[cfg(feature = "ble-ab-ota")] hci: &HciController<B>,
    #[cfg(feature = "ble-ab-ota")] ota: &ota::Service<'_>,
) -> Result<(), Error> {
    const ATTRIBUTES: usize = if cfg!(feature = "ble-ab-ota") { 15 } else { 10 };
    let mut storage = [0; MAX_VALUE];
    #[cfg(feature = "ble-ab-ota")]
    let target_info = ota.target_info();
    let mut table = AttributeTable::<NoopRawMutex, ATTRIBUTES>::new();
    let mut gap = table.add_service(Service::new(0x1800_u16));
    gap.add_characteristic_ro(0x2a00_u16, &NAME[..]).build();
    gap.add_characteristic_ro(0x2a01_u16, &0_u16).build();
    gap.build();
    table.add_service(Service::new(0x1801_u16)).build();
    let mut echo = table.add_service(Service::new(SERVICE));
    let initial: &[u8] = &[0; 8];
    let value = echo
        .add_characteristic(
            VALUE,
            [
                CharacteristicProp::Read,
                CharacteristicProp::Write,
                CharacteristicProp::Notify,
            ],
            initial,
            &mut storage,
        )
        .build()
        .to_raw();
    echo.build();
    #[cfg(feature = "ble-ab-ota")]
    let ota_handle = {
        use crate::ab_ota::wire;
        let mut service = table.add_service(Service::new(wire::SERVICE));
        let value = service
            .add_characteristic_small(wire::VALUE, [CharacteristicProp::Write], 0_u8)
            .build()
            .handle;
        service
            .add_characteristic_ro(wire::TARGET_INFO, &target_info)
            .build();
        service.build();
        value
    };
    let server = AttributeServer::<_, HostPacketPool, ATTRIBUTES, 1>::new(table);

    let interval = core::time::Duration::from_millis(30)
        .try_into()
        .map_err(|_| Error::InvalidValue)?;
    let parameters = AdvertisementParameters {
        interval_min: interval,
        interval_max: interval,
        ..Default::default()
    };
    let mut peripheral = stack.peripheral();
    loop {
        let advertiser = peripheral
            .advertise(
                &parameters,
                Advertisement::ConnectableScannableUndirected {
                    adv_data: &ADVERTISING,
                    scan_data: &RESPONSE,
                },
            )
            .await
            .map_err(|_| Error::Other)?;
        fr29dp_peripheral_observations[0].fetch_add(1, Ordering::Relaxed);
        let link = advertiser.accept().await?.with_attribute_server(&server)?;
        fr29dp_peripheral_observations[1].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "ble-ab-ota")]
        ota::prefer_upgrade_interval(stack, link.raw()).await;
        loop {
            match link.next().await {
                GattConnectionEvent::Disconnected { .. } => break,
                #[cfg(feature = "ble-ab-ota")]
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } if write.handle() == ota_handle => {
                    match ota::write(hci, link.raw(), ota, write).await? {
                        ota::WriteLink::Keep => {}
                        ota::WriteLink::Close => {
                            ota::close(hci, link.raw()).await?;
                            break;
                        }
                        ota::WriteLink::Disconnected => break,
                    }
                }
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } if write.handle() == value.handle => {
                    let mut buf = [0; MAX_VALUE];
                    let len = write.with_data(|offset, bytes| {
                        if offset != 0 || bytes.is_empty() || bytes.len() > MAX_VALUE {
                            return None;
                        }
                        buf[..bytes.len()].copy_from_slice(bytes);
                        Some(bytes.len())
                    });
                    let Some(len) = len else {
                        write
                            .reject(AttErrorCode::INVALID_ATTRIBUTE_VALUE_LENGTH)?
                            .send()
                            .await;
                        continue;
                    };
                    write.accept()?.send().await;
                    fr29dp_peripheral_observations[2].fetch_add(1, Ordering::Relaxed);
                    value.notify_raw(&link, &buf[..len], false).await?;
                }
                GattConnectionEvent::Gatt { event } => event.accept()?.send().await,
                _ => {}
            }
        }
        fr29dp_peripheral_observations[4].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "ble-ab-ota")]
        if ota::after_disconnect(hci, ota).await? {
            return Ok(());
        }
    }
}
