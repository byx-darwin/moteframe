//! Peripheral OTA application shared by both single-link firmware profiles.

use super::{
    ATTRIBUTES, Advertisement, AdvertisementParameters, AdvertisingData, AttributeServer,
    AttributeTable, BleHostError, CommittedValue, CommittedWrites, Connection, ConnectionEvent,
    ControllerError, DefaultPacketPool, Error, GattError, GattIdentity, GattProfile, GattProgress,
    GattReport, GattRunError, HciController, HciError, LinkBackend, NoopRawMutex, Notification,
    OtaReply, Resources, Stack, VALUE_LEN, add_ota_service, build, build_resumable_gap,
    poll_host_runners, request_ota_interval,
};
use crate::ota_roles::MaintenanceOta;
use ble_controller::{AttWriteReply, HciControllerRef};
use ble_host_trouble::host::{
    att::{AttClient, AttReq},
    prelude::{AttErrorCode, GattConnection, GattConnectionEvent, GattEvent},
};
use core::{
    future::{Future, poll_fn},
    pin::{Pin, pin},
    task::Poll,
};

#[cfg(test)]
mod tests;

/// Run authorized OTA and the echo service on a Peripheral-only Host.
///
/// The board owns the controller and wakes this future on radio interrupts
/// and deadlines. Keep one receiver across connections to retain OTA state.
pub async fn run_peripheral_maintenance<B: LinkBackend>(
    hci: &HciController<B>,
    resources: &mut Resources,
    identity: GattIdentity,
    report: impl FnMut(GattReport),
    ota: &impl MaintenanceOta,
) -> GattRunError<B::Error> {
    if AdvertisingData::new(identity.advertising_data).is_err() {
        return GattRunError::Host(BleHostError::BleHost(Error::InvalidValue));
    }
    let stack = build(hci.borrowed(), resources, identity.address);
    let (mut rx, mut control, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run());
    let mut control = pin!(control.run());
    let mut transmit = pin!(async {
        loop {
            let result = tx.run().await;
            if !matches!(
                result,
                Err(BleHostError::Controller(HciError::Controller(
                    ControllerError::State
                )))
            ) {
                return result;
            }
        }
    });
    let mut app = pin!(serve_maintenance(
        &stack,
        hci,
        identity,
        report,
        ota,
        core::future::pending(),
    ));
    poll_fn(|cx| {
        if let Err(error) = hci.service() {
            return Poll::Ready(GattRunError::Host(BleHostError::Controller(error)));
        }
        if let Poll::Ready(result) =
            poll_host_runners(rx.as_mut(), transmit.as_mut(), control.as_mut(), cx)
        {
            return Poll::Ready(
                result
                    .err()
                    .map_or(GattRunError::HostStopped, GattRunError::Host),
            );
        }
        app.as_mut().poll(cx).map(|result| match result {
            Ok(()) => GattRunError::HostStopped,
            Err(error) => error,
        })
    })
    .await
}

/// Serve authorized OTA on the existing Host until a local, safe stop.
///
/// The OTA dispatcher must authorize every request against the actual connection.
/// A disconnect suspends its transport state so the same transfer can resume.
/// Poll the shared Host's lanes while this future runs and through cancellation
/// of an advertiser or acceptor that has not handed the application a link.
pub(crate) async fn serve_maintenance<B, F>(
    stack: &Stack<'_, HciControllerRef<'_, B>, DefaultPacketPool>,
    hci: &HciController<B>,
    identity: GattIdentity,
    mut report: F,
    ota: &impl MaintenanceOta,
    stop: impl Future<Output = ()>,
) -> Result<(), GattRunError<B::Error>>
where
    B: LinkBackend,
    F: FnMut(GattReport),
{
    let mut storage = [0; VALUE_LEN];
    let mut table = AttributeTable::<NoopRawMutex, ATTRIBUTES>::new();
    build_resumable_gap(&mut table, identity.name).map_err(GattRunError::Gap)?;
    let profile = GattProfile::add(&mut table, &mut storage).map_err(|_| GattRunError::Profile)?;
    let ota_handle = add_ota_service(&mut table);
    let server = AttributeServer::<_, DefaultPacketPool, ATTRIBUTES, 1>::new(table);
    let parameters = AdvertisementParameters::default();
    let mut peripheral = stack.peripheral();
    let mut stop = pin!(stop);

    loop {
        let advertising = peripheral.advertise(
            &parameters,
            Advertisement::ConnectableScannableUndirected {
                adv_data: identity.advertising_data,
                scan_data: &[],
            },
        );
        let Some(advertiser) = until_stop(stop.as_mut(), advertising).await else {
            return Ok(());
        };
        let advertiser = advertiser.map_err(GattRunError::Host)?;
        report(GattReport::Advertising);

        let Some(link) = until_stop(stop.as_mut(), advertiser.accept()).await else {
            return Ok(());
        };
        let connection = link
            .and_then(|link| link.with_attribute_server(&server))
            .map_err(|error| GattRunError::Host(BleHostError::BleHost(error)))?;
        request_ota_interval(stack, connection.raw()).await;
        report(GattReport::Connected);

        let result = serve_connection(
            &connection,
            hci,
            &profile,
            ota_handle,
            &mut report,
            ota,
            stop.as_mut(),
        )
        .await;
        if !matches!(result, Ok(SessionEnd::Disconnected)) {
            connection.raw().disconnect();
            wait_for_disconnect(connection.raw()).await;
        }
        let _ = ota.poll_request(None);
        if ota.disconnect_after_reply() {
            poll_fn(|_| match hci.radio_quiet() {
                Ok(true) => Poll::Ready(Ok(())),
                Ok(false) => Poll::Pending,
                Err(error) => Poll::Ready(Err(GattRunError::Host(BleHostError::Controller(error)))),
            })
            .await?;
            ota.radio_idle();
        }
        report(GattReport::Disconnected);
        match result {
            Ok(SessionEnd::Stop) => return Ok(()),
            Ok(SessionEnd::Disconnected | SessionEnd::Reconnect)
            | Err(GattRunError::Gatt(GattError::Host(Error::OutOfMemory))) => {}
            Err(error) => return Err(error),
        }
    }
}

#[derive(Clone, Copy)]
enum SessionEnd {
    Disconnected,
    Reconnect,
    Stop,
}

async fn serve_connection<B, F>(
    connection: &GattConnection<'_, '_, DefaultPacketPool>,
    hci: &HciController<B>,
    profile: &GattProfile,
    ota_handle: u16,
    report: &mut F,
    ota: &impl MaintenanceOta,
    mut stop: Pin<&mut impl Future<Output = ()>>,
) -> Result<SessionEnd, GattRunError<B::Error>>
where
    B: LinkBackend,
    F: FnMut(GattReport),
{
    let mut writes = CommittedWrites::new();
    loop {
        let Some(event) = until_stop(stop.as_mut(), connection.next()).await else {
            return Ok(SessionEnd::Stop);
        };
        let event = match event {
            GattConnectionEvent::Gatt { event } => event,
            GattConnectionEvent::Disconnected { .. } => return Ok(SessionEnd::Disconnected),
            _ => continue,
        };
        let progress = if let AttClient::Request(AttReq::Write { handle, data }) =
            event.payload().incoming()
        {
            let decision = if handle == ota_handle && matches!(event, GattEvent::Write(_)) {
                let Some(decision) = until_stop(
                    pin!(wait_for_disconnect(connection.raw())),
                    poll_fn(|cx| ota.poll_request(Some((connection.raw(), data, cx.waker())))),
                )
                .await
                else {
                    drop(event.into_payload());
                    return Ok(SessionEnd::Disconnected);
                };
                Some(decision)
            } else {
                None
            };
            let Some(progress) = reply_to_write(
                connection.raw(),
                hci,
                profile,
                &mut writes,
                event,
                handle,
                decision,
            )
            .await
            .map_err(GattRunError::Gatt)?
            else {
                return Ok(SessionEnd::Reconnect);
            };
            if ota.disconnect_after_reply() {
                return Ok(SessionEnd::Reconnect);
            }
            progress
        } else {
            profile
                .handle(GattConnectionEvent::Gatt { event }, &mut writes)
                .await
                .map_err(GattRunError::Gatt)?
        };

        let mut bytes = [0; VALUE_LEN];
        let notification = match progress {
            GattProgress::Continue => continue,
            GattProgress::Disconnected => return Ok(SessionEnd::Disconnected),
            #[cfg(not(feature = "wearable-guest-probe"))]
            GattProgress::SdkSubscribed => Notification::SdkSubscription,
            #[cfg(feature = "wearable-guest-probe")]
            GattProgress::SdkSubscribed => continue,
            GattProgress::Committed => {
                let meta = writes
                    .take_into(&mut bytes)
                    .map_err(GattRunError::WriteDelivery)?
                    .ok_or(GattRunError::MissingWrite)?;
                report(GattReport::Committed(CommittedValue {
                    handle: meta.target,
                    length: meta.length,
                    bytes,
                }));
                Notification::Echo(&bytes[..meta.length])
            }
        };
        profile
            .notify(connection, notification)
            .await
            .map_err(GattRunError::Gatt)?;
    }
}

async fn reply_to_write<B: LinkBackend>(
    link: &Connection<'_, DefaultPacketPool>,
    hci: &HciController<B>,
    profile: &GattProfile,
    writes: &mut CommittedWrites,
    event: GattEvent<'_, '_, DefaultPacketPool>,
    handle: u16,
    decision: Option<OtaReply>,
) -> Result<Option<GattProgress>, GattError> {
    let expected = match decision {
        Some(OtaReply::Accepted) => AttWriteReply::Accepted,
        Some(OtaReply::Rejected | OtaReply::Retry) => AttWriteReply::Rejected { handle },
        None => AttWriteReply::Any { handle },
    };
    // Fence every Write Request on this bearer. An early, pipelined write must
    // not match an ordinary profile response still waiting in the Host.
    let Ok(mut receipt) = hci.arm_att_write_receipt(link.handle().raw(), expected) else {
        drop(event.into_payload());
        return Ok(None);
    };
    let send = async {
        let (write, decision) = match (event, decision) {
            (GattEvent::Write(write), Some(decision)) => (write, decision),
            (event, _) => {
                return profile
                    .handle(GattConnectionEvent::Gatt { event }, writes)
                    .await;
            }
        };
        let reply = match decision {
            OtaReply::Accepted => write.accept_unprocessed(),
            OtaReply::Rejected => write.reject(AttErrorCode::VALUE_NOT_ALLOWED),
            OtaReply::Retry => write.reject(AttErrorCode::INSUFFICIENT_RESOURCES),
        };
        reply.map_err(GattError::Host)?.send().await;
        Ok(GattProgress::Continue)
    };
    send_and_drain(send, receipt.wait()).await
}

async fn send_and_drain<T, E>(
    send: impl Future<Output = Result<T, GattError>>,
    acknowledgement: impl Future<Output = Result<(), E>>,
) -> Result<Option<T>, GattError> {
    let mut send = pin!(send);
    let mut acknowledgement = pin!(acknowledgement);
    let mut admitted = None;
    poll_fn(|cx| {
        if admitted.is_none()
            && let Poll::Ready(result) = send.as_mut().poll(cx)
        {
            admitted = Some(result?);
        }
        acknowledgement
            .as_mut()
            .poll(cx)
            .map(|result| match result {
                Ok(()) => Ok(admitted.take()),
                Err(_) => Ok(None),
            })
    })
    .await
}

async fn wait_for_disconnect(link: &Connection<'_, DefaultPacketPool>) {
    while !matches!(link.next().await, ConnectionEvent::Disconnected { .. }) {}
}

async fn until_stop<T>(
    mut stop: Pin<&mut impl Future<Output = ()>>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = pin!(work);
    poll_fn(|cx| {
        if stop.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    })
    .await
}
