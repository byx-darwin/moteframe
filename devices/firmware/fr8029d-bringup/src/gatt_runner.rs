//! Foreground peripheral application over an independently supplied radio backend.

pub use crate::gatt::OtaReply;
use crate::gatt::{
    ATTRIBUTE_COUNT, CommittedWrites, GattError, GattProfile, GattProgress, Notification, VALUE_LEN,
};
use ble_controller::{
    AdvertisingData, Controller, ControllerError, HciController, HciError, LinkBackend,
    RandomAddress, Version,
};
pub use ble_host_trouble::Resources;
#[cfg(any(feature = "ota-ab", feature = "wearable-secure-probe"))]
use ble_host_trouble::host::prelude::{Connection, RequestedConnParams};
use ble_host_trouble::{
    HostPacketPool as DefaultPacketPool, build,
    host::prelude::{
        Advertisement, AdvertisementParameters, AttributeServer, AttributeTable, BleHostError,
        ConnectionEvent, Error, GAP_SERVICE_ATTRIBUTE_COUNT, GapConfig, Stack,
    },
    poll_host_runners,
};
use bt_hci::{cmd::le::LeReadLocalSupportedFeatures, controller::ControllerCmdSync};
#[cfg(feature = "ble-ab-maintenance")]
mod maintenance;
#[cfg(feature = "wearable-secure-probe")]
#[path = "wearable_secure.rs"]
mod secure;
use core::{
    convert::Infallible,
    fmt,
    future::{Future, poll_fn},
    pin::{Pin, pin},
    task::{Context, Poll, Waker},
};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
#[cfg(feature = "ble-ab-maintenance")]
pub use maintenance::run_peripheral_maintenance;
#[cfg(feature = "ble-dual-role-runner")]
pub(crate) use maintenance::serve_maintenance;
use moteframe_ble::WriteBufferError;
#[cfg(feature = "wearable-secure-probe")]
pub use secure::OtaObservation;

const ATTRIBUTES: usize = GAP_SERVICE_ATTRIBUTE_COUNT
    + ATTRIBUTE_COUNT
    + if cfg!(feature = "wearable-guest-probe") {
        9
    } else {
        0
    }
    + if cfg!(feature = "ota-v1") { 3 } else { 0 }
    + if cfg!(feature = "ota-ab") { 3 } else { 0 };

/// Static identity and legacy advertising payload assigned by the board.
#[derive(Clone, Copy)]
pub struct GattIdentity {
    /// Validated random static advertiser address.
    pub address: RandomAddress,
    /// Local HCI version returned during Host initialization.
    pub version: Version,
    /// Readable GAP Device Name.
    pub name: &'static str,
    /// Complete legacy advertising data with a maximum length of 31 bytes.
    pub advertising_data: &'static [u8],
}

impl fmt::Debug for GattIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GattIdentity")
            .field("address", &self.address)
            .field("version", &self.version)
            .field("name", &self.name)
            .field("advertising_data_len", &self.advertising_data.len())
            .finish()
    }
}

/// A full RAM value consumed from the connection's `MoteFrame` write slot.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CommittedValue {
    /// Original attribute handle carried by the write.
    pub handle: u16,
    /// Number of valid bytes at the start of the buffer.
    pub length: usize,
    /// Storage for the value, zero-padded after the accepted bytes.
    pub bytes: [u8; VALUE_LEN],
}

impl fmt::Debug for CommittedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommittedValue")
            .field("handle", &self.handle)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// Application milestones delivered in connection order.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum GattReport {
    /// The Controller enabled legacy connectable advertising.
    Advertising,
    /// The Host accepted a connection and attached the attribute server.
    Connected,
    /// The application consumed a committed write after Host reply admission.
    Committed(CommittedValue),
    /// Device-side authorization or completed image-receiver outcome.
    #[cfg(feature = "wearable-secure-probe")]
    Wearable(OtaObservation),
    /// The Host reported the active connection had ended.
    Disconnected,
}

/// The first fault that stopped a foreground run.
#[derive(Debug)]
pub enum GattRunError<E> {
    /// The GAP configuration was invalid.
    Gap(&'static str),
    /// The upstream table could not accommodate the application profile.
    Profile,
    /// A Host or Controller operation failed.
    Host(BleHostError<HciError<E>>),
    /// A GATT event could not be handled.
    Gatt(GattError),
    /// An application write could not be consumed.
    WriteDelivery(WriteBufferError),
    /// The profile reported a commit without a complete value.
    MissingWrite,
    /// A background Host lane returned without a fault.
    HostStopped,
}

/// Foreground application hooks used by the event-driven GATT runner.
pub trait GattApplication {
    /// Scratch storage for the application response.
    type Response: Default;

    /// Restore application state before advertising starts.
    fn on_boot(&self) {}

    /// Service application work after the radio has advanced.
    fn poll(&self) {}

    /// Release connection resources after the link has disconnected.
    fn on_disconnect(&self) {}

    /// Select the Notify payload for a completed write.
    ///
    /// The runner sends responses of 1 to [`VALUE_LEN`] bytes. Other lengths
    /// skip notification and leave the committed write and connection intact.
    fn response<'a>(&self, value: &'a [u8], _scratch: &'a mut Self::Response) -> &'a [u8] {
        value
    }
}

impl GattApplication for () {
    type Response = ();
}

/// Polls upstream Host tasks and runs the lab peripheral until the first fault.
///
/// Pin and poll on a single foreground executor with a board-provided critical
/// section and Embassy monotonic time driver. Leave the table and value alive
/// across connections. The reporter should return promptly to allow radio polling.
///
/// Returns the first fault for the board to handle after the pending tasks drop.
pub fn run<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
) -> impl Future<Output = GattRunError<B::Error>> {
    #[cfg(feature = "ble-gatt-dle")]
    {
        // Borrow the endpoint so moving the Host does not copy long-packet queues
        // into another future on the BLE task stack.
        async move {
            let hci = HciController::new(Controller::new(backend, identity.version));
            run_hci::<false, _, _, _>(
                hci.borrowed(),
                resources,
                identity,
                report,
                None,
                &(),
                || Ok(()),
                #[cfg(feature = "ota-ab")]
                None,
            )
            .await
        }
    }
    #[cfg(not(feature = "ble-gatt-dle"))]
    {
        let hci = HciController::new(Controller::new(backend, identity.version));
        run_hci::<false, _, _, _>(
            hci,
            resources,
            identity,
            report,
            None,
            &(),
            || Ok(()),
            #[cfg(feature = "ota-ab")]
            None,
        )
    }
}

/// Runs the same GATT application with owner-driven radio service.
/// The board advances the radio on IRQ, timer and software wakes, including
/// while the Host receive lane is blocked.
#[cfg(all(feature = "ble-gatt-event-driven", not(feature = "ble-gatt-dle")))]
pub async fn run_event_driven<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
) -> GattRunError<B::Error> {
    run_events(backend, resources, identity, report, None).await
}

/// Runs the event-driven Host with its controller queues borrowed in place.
#[cfg(all(feature = "ble-gatt-event-driven", feature = "ble-gatt-dle"))]
pub fn run_event_driven<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
) -> impl Future<Output = GattRunError<B::Error>> {
    run_event_driven_with_application(backend, resources, identity, report, None, ())
}

/// Runs the event-driven GATT profile with the supplied foreground application.
/// An optional OTA receiver is used when the OTA service is enabled.
#[cfg(feature = "ble-gatt-event-driven")]
pub fn run_event_driven_with_application<
    B: LinkBackend,
    F: FnMut(GattReport),
    A: GattApplication,
>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    ota: Option<ImmediateOta<'_>>,
    application: A,
) -> impl Future<Output = GattRunError<B::Error>> {
    run_event_driven_with_callback(
        backend,
        resources,
        identity,
        report,
        ota.map(OtaCallback::Immediate),
        application,
    )
}

#[cfg(feature = "ble-gatt-event-driven")]
fn run_event_driven_with_callback<B: LinkBackend, F: FnMut(GattReport), A: GattApplication>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    ota: Option<OtaCallback<'_>>,
    application: A,
) -> impl Future<Output = GattRunError<B::Error>> {
    // Construct the controller before pinning the Host future. Initializing its
    // long-packet queues inside the nested poll frame exceeds the SRAM task stack.
    let hci = HciController::new_with_external_wake(Controller::new(backend, identity.version));
    async move {
        run_hci::<true, _, _, _>(
            hci.borrowed(),
            resources,
            identity,
            report,
            ota,
            &application,
            || hci.service(),
            #[cfg(feature = "ota-ab")]
            Some(&|| hci.has_active_connection()),
        )
        .await
    }
}

/// Run the event-driven Host with the resumable OTA write service. A `None`
/// frame signals a new connection so the receiver can suspend its session.
#[cfg(all(feature = "ble-gatt-event-driven", feature = "ota-v1"))]
pub async fn run_event_driven_ota<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    receive: &mut dyn FnMut(Option<&[u8]>) -> bool,
) -> GattRunError<B::Error> {
    run_events(
        backend,
        resources,
        identity,
        report,
        Some(OtaCallback::Immediate(receive)),
    )
    .await
}

/// Run the same GATT OTA service with cooperatively polled write handling.
/// Pending steps must arrange a wake and accept the same frame on the next
/// poll. A `None` frame signals that the connection ended.
#[cfg(all(
    feature = "ble-gatt-event-driven",
    any(feature = "ota-ab", feature = "wearable-secure-probe")
))]
pub fn run_event_driven_stepped_ota<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    receive: SteppedOta<'_>,
) -> impl Future<Output = GattRunError<B::Error>> {
    run_event_driven_with_callback(
        backend,
        resources,
        identity,
        report,
        Some(OtaCallback::Stepped(receive)),
        (),
    )
}

/// Run the A/B maintenance receiver with radio-budgeted steps.
#[cfg(all(feature = "ble-gatt-event-driven", feature = "ota-ab"))]
pub use run_event_driven_stepped_ota as run_event_driven_ab_ota;

type ImmediateOta<'a> = &'a mut dyn FnMut(Option<&[u8]>) -> bool;
#[cfg(any(feature = "ota-ab", feature = "wearable-secure-probe"))]
type SteppedOta<'a> = &'a mut dyn FnMut(Option<(&[u8], &Waker)>) -> Poll<OtaReply>;

enum OtaCallback<'a> {
    #[cfg_attr(
        not(feature = "ble-gatt-event-driven"),
        allow(dead_code, reason = "Only the event-driven runner enables OTA")
    )]
    Immediate(ImmediateOta<'a>),
    #[cfg(any(feature = "ota-ab", feature = "wearable-secure-probe"))]
    #[cfg_attr(
        not(feature = "ble-gatt-event-driven"),
        allow(
            dead_code,
            reason = "Dual-role OTA uses its own connection-aware dispatcher"
        )
    )]
    Stepped(SteppedOta<'a>),
}

impl OtaCallback<'_> {
    fn poll(&mut self, request: Option<(&[u8], &Waker)>) -> Poll<OtaReply> {
        match self {
            Self::Immediate(receive) => Poll::Ready(if receive(request.map(|(frame, _)| frame)) {
                OtaReply::Accepted
            } else {
                OtaReply::Rejected
            }),
            #[cfg(any(feature = "ota-ab", feature = "wearable-secure-probe"))]
            Self::Stepped(receive) => receive(request),
        }
    }
}

#[cfg(all(
    feature = "ble-gatt-event-driven",
    any(not(feature = "ble-gatt-dle"), feature = "ota-v1")
))]
async fn run_events<B: LinkBackend, F: FnMut(GattReport)>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    ota: Option<OtaCallback<'_>>,
) -> GattRunError<B::Error> {
    let hci = HciController::new_with_external_wake(Controller::new(backend, identity.version));
    run_hci::<true, _, _, _>(
        hci.borrowed(),
        resources,
        identity,
        report,
        ota,
        &(),
        || hci.service(),
        #[cfg(feature = "ota-ab")]
        None,
    )
    .await
}

#[cfg_attr(
    feature = "ota-ab",
    allow(
        clippy::too_many_arguments,
        reason = "Inject the board transport and its link state"
    )
)]
async fn run_hci<const EXTERNAL: bool, C, E, F>(
    hci: C,
    resources: &mut Resources,
    identity: GattIdentity,
    report: F,
    ota: Option<OtaCallback<'_>>,
    application: &impl GattApplication,
    mut service: impl FnMut() -> Result<(), HciError<E>>,
    #[cfg(feature = "ota-ab")] radio_has_link: Option<&dyn Fn() -> bool>,
) -> GattRunError<E>
where
    C: ble_host_trouble::host::Controller<Error = HciError<E>>
        + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    E: fmt::Debug,
    F: FnMut(GattReport),
{
    if AdvertisingData::new(identity.advertising_data).is_err() {
        return GattRunError::Host(BleHostError::BleHost(Error::InvalidValue));
    }
    let stack = build(hci, resources, identity.address);
    let (mut rx, mut control, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run());
    let mut transmit = pin!(async {
        loop {
            let result = tx.run().await;
            // For an initialized Host's data ACL, State from send_acl
            // denotes a backpressured write from an ended connection.
            if !EXTERNAL
                || !matches!(
                    result,
                    Err(BleHostError::Controller(HciError::Controller(
                        ControllerError::State
                    )))
                )
            {
                return result;
            }
        }
    });
    let mut control = pin!(control.run());
    #[cfg(feature = "wearable-secure-probe")]
    let mut app = pin!(secure::serve(&stack, identity, report, ota));
    #[cfg(not(feature = "wearable-secure-probe"))]
    let mut app = pin!(serve(
        &stack,
        identity,
        report,
        ota,
        application,
        #[cfg(feature = "ota-ab")]
        radio_has_link,
    ));
    poll_fn(|cx| {
        if let Err(error) = service() {
            return Poll::Ready(GattRunError::Host(BleHostError::Controller(error)));
        }
        application.poll();
        let result = if EXTERNAL {
            // The Controller has already advanced. Deliver its observations
            // before the Host resumes any outgoing data.
            poll_host_runners(rx.as_mut(), transmit.as_mut(), control.as_mut(), cx)
        } else {
            poll_host_runners(transmit.as_mut(), rx.as_mut(), control.as_mut(), cx)
        };
        if let Poll::Ready(result) = result {
            return Poll::Ready(
                result
                    .err()
                    .map_or(GattRunError::HostStopped, GattRunError::Host),
            );
        }
        let application = if EXTERNAL {
            poll_application(app.as_mut(), cx)
        } else {
            app.as_mut().poll(cx)
        };
        application.map(|result| match result {
            Ok(never) => match never {},
            Err(error) => error,
        })
    })
    .await
}

// Keep the application poll frame separate from the controller and Host lanes.
#[inline(never)]
fn poll_application<F: Future>(app: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<F::Output> {
    app.poll(cx)
}

#[cfg(feature = "ota-v1")]
fn add_ota_service(table: &mut AttributeTable<'_, NoopRawMutex, ATTRIBUTES>) -> u16 {
    use ble_host_trouble::host::prelude::{CharacteristicProp, Service};
    let mut service = table.add_service(Service::new(
        0x2f8029e0_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes(),
    ));
    let handle = service
        .add_characteristic_small(
            0x2f8029e1_7ff7_48b0_a64e_d6ebc735b251_u128.to_le_bytes(),
            [CharacteristicProp::Write],
            0_u8,
        )
        .build()
        .handle;
    service.build();
    handle
}

fn build_gap<'d>(
    table: &mut AttributeTable<'d, NoopRawMutex, ATTRIBUTES>,
    name: &'d str,
    ota: Option<&OtaCallback<'_>>,
) -> Result<(), &'static str> {
    #[cfg(not(feature = "ota-ab"))]
    let _ = ota;
    #[cfg(feature = "ota-ab")]
    if matches!(ota, Some(OtaCallback::Stepped(_))) {
        return build_resumable_gap(table, name);
    }
    GapConfig::default(name).build(table)
}

#[cfg(feature = "ota-ab")]
fn build_resumable_gap<'d>(
    table: &mut AttributeTable<'d, NoopRawMutex, ATTRIBUTES>,
    name: &'d str,
) -> Result<(), &'static str> {
    use ble_host_trouble::host::prelude::{
        CharacteristicProp, Service, appearance, characteristic, service,
    };
    if name.len() > 22 {
        return Err("Device name is too long. Max length is 22 bytes");
    }
    let mut gap = table.add_service(Service::new(service::GAP));
    gap.add_characteristic_ro(characteristic::DEVICE_NAME, name);
    gap.add_characteristic_ro(characteristic::APPEARANCE, &appearance::UNKNOWN);
    gap.build();

    // Give cache-aware clients a real Generic Attribute service to probe.
    // The database stays fixed for the lifetime of this BLE identity.
    let mut gatt = table.add_service(Service::new(service::GATT));
    gatt.add_characteristic_small(
        characteristic::SERVICE_CHANGED,
        [CharacteristicProp::Indicate],
        [0_u8; 4],
    );
    gatt.build();
    Ok(())
}

#[cfg(any(feature = "ota-ab", feature = "wearable-secure-probe"))]
async fn request_ota_interval<C>(
    stack: &Stack<'_, C, DefaultPacketPool>,
    link: &Connection<'_, DefaultPacketPool>,
) where
    C: ble_host_trouble::host::Controller + ControllerCmdSync<LeReadLocalSupportedFeatures>,
{
    use embassy_time::Duration;

    if link.params().conn_interval < Duration::from_millis(55) {
        // Ask once. The central decides whether to change its timing.
        // The board still checks each actual radio deadline.
        let _ = link
            .update_connection_params(
                stack,
                &RequestedConnParams {
                    min_connection_interval: Duration::from_millis(60),
                    max_connection_interval: Duration::from_millis(75),
                    supervision_timeout: Duration::from_secs(2),
                    ..Default::default()
                },
            )
            .await;
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep the single-connection GATT and reply state in one future"
)]
#[cfg_attr(
    feature = "wearable-secure-probe",
    allow(
        dead_code,
        reason = "The secure image selects a separate attribute table and ingress"
    )
)]
async fn serve<C, E, F, A: GattApplication>(
    stack: &Stack<'_, C, DefaultPacketPool>,
    identity: GattIdentity,
    mut report: F,
    mut ota: Option<OtaCallback<'_>>,
    application: &A,
    #[cfg(feature = "ota-ab")] radio_has_link: Option<&dyn Fn() -> bool>,
) -> Result<Infallible, GattRunError<E>>
where
    C: ble_host_trouble::host::Controller<Error = HciError<E>>
        + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    E: fmt::Debug,
    F: FnMut(GattReport),
{
    let mut storage = [0; VALUE_LEN];
    let mut table = AttributeTable::<NoopRawMutex, ATTRIBUTES>::new();
    build_gap(&mut table, identity.name, ota.as_ref()).map_err(GattRunError::Gap)?;
    let profile = GattProfile::add(&mut table, &mut storage).map_err(|_| GattRunError::Profile)?;
    #[cfg(feature = "ota-v1")]
    let ota_handle = ota.as_ref().map(|_| add_ota_service(&mut table));
    #[cfg(not(feature = "ota-v1"))]
    let ota_handle = None;
    #[cfg(feature = "wearable-guest-probe")]
    let wearable = crate::wearable_guest::Profile::add(&mut table);
    let server = AttributeServer::<_, DefaultPacketPool, ATTRIBUTES, 1>::new(table);
    let mut parameters = AdvertisementParameters::default();
    if cfg!(all(
        feature = "ble-gatt-mac-probe",
        not(feature = "ble-gatt-xip")
    )) {
        // Increase the chances of overlapping the Mac's initiator scan window.
        let interval = core::time::Duration::from_millis(30)
            .try_into()
            .map_err(|_| GattRunError::Profile)?;
        parameters.interval_min = interval;
        parameters.interval_max = interval;
    }
    let mut peripheral = stack.peripheral();
    application.on_boot();
    loop {
        let acceptor = peripheral
            .advertise(
                &parameters,
                Advertisement::ConnectableScannableUndirected {
                    adv_data: identity.advertising_data,
                    scan_data: &[],
                },
            )
            .await
            .map_err(GattRunError::Host)?;
        report(GattReport::Advertising);
        let connection = acceptor
            .accept()
            .await
            .and_then(|connection| connection.with_attribute_server(&server))
            .map_err(|error| GattRunError::Host(BleHostError::BleHost(error)))?;
        #[cfg(feature = "ota-ab")]
        let stepped = matches!(ota.as_ref(), Some(OtaCallback::Stepped(_)));
        #[cfg(feature = "ota-ab")]
        if stepped {
            request_ota_interval(stack, connection.raw()).await;
        }
        if let Some(receive @ OtaCallback::Immediate(_)) = ota.as_mut() {
            let _ = receive.poll(None);
        }
        report(GattReport::Connected);
        let is_connected = || {
            #[cfg(feature = "ota-ab")]
            if stepped {
                return connection.raw().is_connected();
            }
            true
        };
        #[cfg(feature = "wearable-guest-probe")]
        let mut wearable_session = moteframe_wearable_protocol::Session::new();
        let mut writes = CommittedWrites::new();
        let out_of_memory = loop {
            if !is_connected() {
                break false;
            }
            let mut bytes = [0; VALUE_LEN];
            let mut response = A::Response::default();
            let event = connection.next().await;
            #[cfg(feature = "wearable-guest-probe")]
            let event = match wearable
                .handle(&connection, &mut wearable_session, event)
                .await
            {
                Ok(Some(event)) => event,
                Ok(None) => continue,
                Err(GattError::Host(Error::OutOfMemory)) => break true,
                Err(error) => return Err(GattRunError::Gatt(error)),
            };
            let notification = match profile
                .handle_with_ota(
                    event,
                    &mut writes,
                    ota_handle,
                    &mut |frame, waker| {
                        ota.as_mut().map_or(Poll::Ready(OtaReply::Rejected), |f| {
                            f.poll(Some((frame, waker)))
                        })
                    },
                    #[cfg(feature = "ota-ab")]
                    &is_connected,
                )
                .await
            {
                Err(GattError::Host(Error::OutOfMemory)) => break true,
                Err(error) => return Err(GattRunError::Gatt(error)),
                Ok(GattProgress::Continue) => continue,
                #[cfg(not(feature = "wearable-guest-probe"))]
                Ok(GattProgress::SdkSubscribed) => Notification::SdkSubscription,
                #[cfg(feature = "wearable-guest-probe")]
                Ok(GattProgress::SdkSubscribed) => continue,
                Ok(GattProgress::Committed) => {
                    let meta = writes
                        .take_into(&mut bytes)
                        .map_err(GattRunError::WriteDelivery)?
                        .ok_or(GattRunError::MissingWrite)?;
                    report(GattReport::Committed(CommittedValue {
                        handle: meta.target,
                        length: meta.length,
                        bytes,
                    }));
                    let reply = application.response(&bytes[..meta.length], &mut response);
                    if reply.is_empty() || reply.len() > VALUE_LEN {
                        continue;
                    }
                    Notification::Echo(reply)
                }
                Ok(GattProgress::Disconnected) => break false,
            };
            match profile.notify(&connection, notification).await {
                Err(GattError::Host(Error::OutOfMemory)) => break true,
                Err(error) => return Err(GattRunError::Gatt(error)),
                Ok(()) => {}
            }
        };
        if out_of_memory && is_connected() {
            // A write may already have been accepted. Do not replay it.
            let link = connection.raw();
            link.disconnect();
            while !matches!(link.next().await, ConnectionEvent::Disconnected { .. }) {}
        }
        #[cfg(feature = "ota-ab")]
        if let Some(receive @ OtaCallback::Stepped(_)) = ota.as_mut() {
            let _ = receive.poll(None);
            if let Some(radio_has_link) = radio_has_link {
                // TrouBLE stops reporting Connected when it requests a local
                // disconnect. Keep servicing the radio until termination.
                poll_fn(|_| {
                    if radio_has_link() {
                        Poll::Pending
                    } else {
                        Poll::Ready(())
                    }
                })
                .await;
            }
        }
        report(GattReport::Disconnected);
        application.on_disconnect();
    }
}
