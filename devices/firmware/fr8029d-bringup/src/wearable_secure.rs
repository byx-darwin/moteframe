//! Commissioned board profile. Only this loop owns the encrypted ingress and OTA receiver.
use super::{DefaultPacketPool, GattIdentity, GattReport, GattRunError, OtaCallback, OtaReply};
use ble_controller::HciError;
use ble_host_trouble::host::{
    att::{AttClient, AttReq},
    prelude::{
        Advertisement, AdvertisementParameters, AttErrorCode, AttributeServer, AttributeTable,
        BleHostError, Characteristic, CharacteristicProp, Error, GAP_SERVICE_ATTRIBUTE_COUNT,
        GapConfig, GattConnection, GattConnectionEvent, GattEvent, PermissionLevel, Service, Stack,
    },
};
use bt_hci::{cmd::le::LeReadLocalSupportedFeatures, controller::ControllerCmdSync};
use core::{convert::Infallible, fmt, future::poll_fn, task::Poll};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use moteframe_wearable_protocol::{
    Authenticator, SoftwareAuth, Status,
    endpoint::{Endpoint, Link},
};

#[path = "wearable_data_trace.rs"]
mod data_trace;
#[used]
static OTA_DATA_TRACE: data_trace::DataTrace = data_trace::DataTrace::new();
// Set a decimal offset on the bench build to retain this packet even after later writes.
const FOCUS_OFFSET: Option<u32> = match option_env!("FR29_OTA_TRACE_OFFSET") {
    None => None,
    Some(text) => match u32::from_str_radix(text, 10) {
        Ok(offset) => Some(offset),
        Err(_) => panic!("FR29_OTA_TRACE_OFFSET must be a decimal u32"),
    },
};
#[used]
static OTA_DATA_FOCUS: [data_trace::DataTrace; FOCUS_OFFSET.is_some() as usize] =
    [const { data_trace::DataTrace::new() }; FOCUS_OFFSET.is_some() as usize];

fn trace_data(write: data_trace::DataWrite, record: impl Fn(&data_trace::DataTrace, u32)) {
    let ms = u32::try_from(embassy_time::Instant::now().as_millis()).unwrap_or(u32::MAX);
    write.record(
        &OTA_DATA_TRACE,
        FOCUS_OFFSET.zip(OTA_DATA_FOCUS.first()),
        |trace| record(trace, ms),
    );
}

#[path = "wearable_policy.rs"]
mod policy;
pub use policy::OtaObservation;
use policy::{BoardPolicy, poll_ota};

const FIXTURE: &[u8; 38] = include_bytes!(env!("FR29_WEARABLE_CREDENTIAL_FILE"));
const N: usize = GAP_SERVICE_ATTRIBUTE_COUNT + 9 + 3;
const BASE: u128 = 0x2f80_29f0_7ff7_48b0_a64e_d6eb_c735_b251;
const fn uuid(n: u128) -> [u8; 16] {
    (BASE + (n << 96)).to_le_bytes()
}

fn nonce() -> Result<[u8; 16], Status> {
    let mut bytes = [0; 16];
    fr8029d_chip::trng::fill(&mut bytes).map_err(|_| Status::Unavailable)?;
    Ok(bytes)
}

pub(super) async fn serve<C, E>(
    stack: &Stack<'_, C, DefaultPacketPool>,
    identity: GattIdentity,
    mut report: impl FnMut(GattReport),
    ota: Option<OtaCallback<'_>>,
) -> Result<Infallible, GattRunError<E>>
where
    C: ble_host_trouble::host::Controller<Error = HciError<E>>
        + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    E: fmt::Debug,
{
    // The board build pins and opens exactly one ROM-layout receiver.
    let Some(mut receive) = ota else {
        return Err(GattRunError::Profile);
    };
    let mut table = AttributeTable::<NoopRawMutex, N>::new();
    GapConfig::default(identity.name)
        .build(&mut table)
        .map_err(GattRunError::Gap)?;
    let profile = Profile::add(&mut table);
    let server = AttributeServer::<_, DefaultPacketPool, N, 1>::new(table);
    let mut peripheral = stack.peripheral();
    let parameters = AdvertisementParameters::default();
    let host = |e| GattRunError::Host(BleHostError::BleHost(e));
    let mut auth = SoftwareAuth::new(
        FIXTURE[..6].try_into().map_err(|_| GattRunError::Profile)?,
        FIXTURE[6..22]
            .try_into()
            .map_err(|_| GattRunError::Profile)?,
        nonce,
    );
    let upgrade = FIXTURE[22..]
        .try_into()
        .map_err(|_| GattRunError::Profile)?;
    loop {
        let advertising = peripheral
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
        let conn = advertising
            .accept()
            .await
            .and_then(|raw| raw.with_attribute_server(&server))
            .map_err(host)?;
        report(GattReport::Connected);
        // No bond storage on the EVB. Each physical connection performs LESC again.
        let mut endpoint = Endpoint::new();
        // USB-powered EVB has no fuel gauge. Supply the explicit acceptance fixture.
        let mut board = BoardPolicy::new(upgrade, Some((80, false)));
        conn.raw().set_bondable(false).map_err(host)?;
        conn.raw().request_security().map_err(host)?;

        let result = profile
            .exchange(
                stack,
                &conn,
                &mut endpoint,
                &mut board,
                &mut auth,
                &mut receive,
                |o| {
                    report(GattReport::Wearable(o));
                },
            )
            .await;
        endpoint.disconnect(&mut board);
        let _ = receive.poll(None);
        if result.is_err() && conn.raw().is_connected() {
            conn.raw().disconnect();
            while !matches!(conn.next().await, GattConnectionEvent::Disconnected { .. }) {}
        }
        report(GattReport::Disconnected);
    }
}

struct Profile {
    write_handle: u16,
    control: Characteristic<[u8]>,
    data: Characteristic<[u8]>,
    ota_handle: u16,
}

impl Profile {
    fn add(table: &mut AttributeTable<'_, NoopRawMutex, N>) -> Self {
        let mut service = table.add_service(Service::new(uuid(0)));
        let secure = PermissionLevel::EncryptionRequired;
        let write_handle = service
            .add_characteristic_small(uuid(1), [CharacteristicProp::Write], 0_u8)
            .write_permission(secure)
            .build()
            .handle;
        let control = service
            .add_characteristic_small(uuid(2), [CharacteristicProp::Notify], 0_u8)
            .cccd_permission(secure)
            .build()
            .to_raw();
        let data = service
            .add_characteristic_small(uuid(3), [CharacteristicProp::Notify], 0_u8)
            .cccd_permission(secure)
            .build()
            .to_raw();
        service.build();
        let mut ota_service = table.add_service(Service::new((BASE - (0x10 << 96)).to_le_bytes()));
        let ota_handle = ota_service
            .add_characteristic_small(
                (BASE - (0x0f << 96)).to_le_bytes(),
                [CharacteristicProp::Write],
                0_u8,
            )
            .write_permission(secure)
            .build()
            .handle;
        ota_service.build();

        Self {
            write_handle,
            control,
            data,
            ota_handle,
        }
    }

    fn update_subscription(
        &self,
        handle: u16,
        value: &[u8],
        endpoint: &mut Endpoint,
        board: &mut BoardPolicy,
        mut link: Link,
    ) -> Result<(), AttErrorCode> {
        if !matches!(value, [0 | 1, 0]) {
            return Err(AttErrorCode::VALUE_NOT_ALLOWED);
        }
        let enabled = value == [1, 0];
        if Some(handle) == self.control.cccd_handle {
            link.control_notify = enabled;
        } else {
            if enabled && !endpoint.authenticated() {
                return Err(AttErrorCode::INSUFFICIENT_AUTHORISATION);
            }
            link.data_notify = enabled;
        }
        endpoint.update(board, link);
        Ok(())
    }

    fn link(&self, conn: &GattConnection<'_, '_, DefaultPacketPool>) -> Link {
        Link {
            encrypted: conn.raw().security_level().is_ok_and(|v| v.encrypted()),
            control_notify: self.control.should_notify(conn),
            data_notify: self.data.should_notify(conn),
            att_mtu: conn.raw().att_mtu(),
            value_limit: 244,
        }
    }

    async fn receive_ota(
        &self,
        conn: &GattConnection<'_, '_, DefaultPacketPool>,
        endpoint: &mut Endpoint,
        board: &mut BoardPolicy,
        value: &[u8],
        receive: &mut OtaCallback<'_>,
        mut observe: impl FnMut(OtaObservation),
    ) -> Option<Result<(), Status>> {
        let mut was_pending = false;
        poll_fn(|cx| {
            if !conn.raw().is_connected() {
                return Poll::Ready(None);
            }
            // A pending Flash operation may span multiple connection events.
            // Recheck live security and the installation grant on each attempt.
            endpoint.update(board, self.link(conn));
            let admission = endpoint.ota(board, value);
            if board.take_suspension() || (was_pending && admission.is_err()) {
                let _ = receive.poll(None);
            }
            let progress = poll_ota(
                admission,
                || {
                    receive
                        .poll(Some((value, cx.waker())))
                        .map(|reply| match reply {
                            OtaReply::Accepted => Ok(()),
                            OtaReply::Rejected => Err(Status::Format),
                            OtaReply::Retry => Err(Status::Unavailable),
                        })
                },
                &mut observe,
            );
            was_pending = progress.is_pending();
            progress.map(Some)
        })
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Keep ATT event ownership and its response order in the connection loop"
    )]
    async fn exchange<C>(
        &self,
        stack: &Stack<'_, C, DefaultPacketPool>,
        conn: &GattConnection<'_, '_, DefaultPacketPool>,
        endpoint: &mut Endpoint,
        board: &mut BoardPolicy,
        auth: &mut impl Authenticator,
        receive: &mut OtaCallback<'_>,
        mut observe: impl FnMut(OtaObservation),
    ) -> Result<(), Error>
    where
        C: ble_host_trouble::host::Controller + ControllerCmdSync<LeReadLocalSupportedFeatures>,
    {
        let mut interval_requested = false;
        loop {
            let event = conn.next().await;
            let link = self.link(conn);
            endpoint.update(board, link);
            if board.take_suspension() {
                let _ = receive.poll(None);
            }
            let write = match event {
                GattConnectionEvent::Disconnected { .. } => return Ok(()),
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } => write,
                GattConnectionEvent::Gatt {
                    event: GattEvent::NotAllowed(denied),
                } if !link.encrypted
                    && matches!(denied.payload().incoming(),
                        AttClient::Request(AttReq::Write {handle,..}) if handle==self.ota_handle) =>
                {
                    observe(OtaObservation::CleartextDenied);
                    denied.accept()?.send().await;
                    continue;
                }
                GattConnectionEvent::Gatt { event } => {
                    event.accept()?.send().await;
                    continue;
                }
                _ => continue,
            };
            let AttClient::Request(AttReq::Write {
                handle,
                data: value,
            }) = write.payload().incoming()
            else {
                // Dropping the WriteEvent directly would auto-accept a Write Command.
                drop(write.into_payload());
                continue;
            };
            let mut pending = heapless::Vec::<u8, 20>::new();
            let mut data_write = None;
            let reply = if !link.encrypted {
                if handle == self.ota_handle {
                    observe(OtaObservation::CleartextDenied);
                }
                write.reject(AttErrorCode::INSUFFICIENT_ENCRYPTION)
            } else if handle == self.write_handle {
                if link.control_notify {
                    endpoint
                        .control(
                            board,
                            auth,
                            embassy_time::Instant::now().as_millis(),
                            value,
                            |frame| {
                                pending
                                    .extend_from_slice(frame)
                                    .map_err(|_| Status::Unavailable)
                            },
                        )
                        .map_err(|_| Error::InvalidValue)?;
                    write.accept_unprocessed()
                } else {
                    write.reject(AttErrorCode::CCCD_IMPROPERLY_CONFIGURED)
                }
            } else if Some(handle) == self.control.cccd_handle
                || Some(handle) == self.data.cccd_handle
            {
                match self.update_subscription(handle, value, endpoint, board, link) {
                    Ok(()) => write.accept(),
                    Err(code) => write.reject(code),
                }
            } else if handle == self.ota_handle {
                // The receiver completes verification before reporting success.
                data_write = data_trace::DataWrite::parse(value);
                if let Some(data) = data_write {
                    trace_data(data, |trace, ms| trace.record_arrival(data, ms));
                }
                if !interval_requested
                    && matches!(receive, OtaCallback::Stepped(_))
                    && matches!(
                        endpoint.ota(board, value),
                        Ok(moteframe_wearable_protocol::ota::OtaFrame::Begin { .. }
                            | moteframe_wearable_protocol::ota::OtaFrame::Resume { .. }
                            | moteframe_wearable_protocol::ota::OtaFrame::Finish)
                    )
                {
                    interval_requested = true;
                    super::request_ota_interval(stack, conn.raw()).await;
                }
                let result = self
                    .receive_ota(conn, endpoint, board, value, receive, &mut observe)
                    .await;
                let Some(result) = result else {
                    drop(write.into_payload());
                    return Ok(());
                };
                if let Some(data) = data_write {
                    trace_data(data, |trace, ms| trace.handle(data, result, ms));
                }
                match result {
                    Err(Status::Unauthenticated | Status::Forbidden) => {
                        write.reject(AttErrorCode::INSUFFICIENT_AUTHORISATION)
                    }
                    Ok(()) => write.accept_unprocessed(),
                    Err(Status::Unavailable) => write.reject(AttErrorCode::INSUFFICIENT_RESOURCES),
                    _ => write.reject(AttErrorCode::VALUE_NOT_ALLOWED),
                }
            } else {
                write.accept()
            };
            if board.take_suspension() {
                let _ = receive.poll(None);
            }
            reply?.send().await;
            if let Some(data) = data_write {
                trace_data(data, |trace, ms| trace.submit(data, ms));
            }
            if !pending.is_empty() {
                self.control.notify_raw(conn, &pending, false).await?;
            }
        }
    }
}
