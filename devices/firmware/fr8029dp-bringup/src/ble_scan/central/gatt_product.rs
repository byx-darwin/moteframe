//! Long-lived product subscriptions driven by the shared foreground runner.

use crate::local_maintenance::{CentralGatt, GattSession, GattWriteOutcome};
use ble_host_trouble::{
    HostPacketPool,
    central_client::DiscoveryError,
    host::prelude::{BleHostError, Connection, Controller, Error, GattClient, Stack},
};
use core::{
    future::{Future, poll_fn},
    pin::pin,
    task::Poll,
};
use embassy_time::{Duration, with_timeout};

const OPEN: u32 = 53;
const SERVICE: u32 = 54;
const CHARACTERISTIC: u32 = 55;
const PROPERTIES: u32 = 56;
const SUBSCRIBE: u32 = 57;
const SETUP_TIMEOUT: u32 = 58;
const WRITE_UNCERTAIN: u32 = 59;
const LINK_ENDED: u32 = 60;

pub(super) async fn serve<C: Controller>(
    stack: &Stack<'_, C, HostPacketPool>,
    link: &Connection<'_, HostPacketPool>,
    profile: CentralGatt,
    session: &GattSession<'_>,
) -> Result<(), u32> {
    let timeout = Duration::from_millis(u64::from(profile.operation_ms.get()));
    let client = with_timeout(timeout, GattClient::<_, _, 1>::new(stack, link))
        .await
        .map_err(|_| SETUP_TIMEOUT)?
        .map_err(|_| OPEN)?;
    let mut host = pin!(client.task());
    let mut product = pin!(async {
        let (value, mut listener) = with_timeout(timeout, async {
            let value = profile
                .endpoint
                .discover(&client)
                .await
                .map_err(|error| match error {
                    DiscoveryError::Service(_) => SERVICE,
                    DiscoveryError::Characteristic(_) => CHARACTERISTIC,
                    DiscoveryError::Properties => PROPERTIES,
                })?;
            let listener = client
                .subscribe(&value, false)
                .await
                .map_err(|_| SUBSCRIBE)?;
            Ok::<_, u32>((value, listener))
        })
        .await
        .map_err(|_| SETUP_TIMEOUT)??;
        session.ready();
        let mut receive = pin!(async {
            loop {
                session.receive(listener.next().await.as_ref());
            }
        });
        let mut send = pin!(async {
            while let Some(packet) = poll_fn(|_| {
                if session.should_close() {
                    Poll::Ready(None)
                } else {
                    match session.take_write() {
                        Some(packet) => Poll::Ready(Some(packet)),
                        None => Poll::Pending,
                    }
                }
            })
            .await
            {
                let result = with_timeout(
                    timeout,
                    client.write_characteristic(&value, packet.as_slice()),
                )
                .await;
                let status = match result {
                    Ok(Ok(())) => GattWriteOutcome::Acknowledged,
                    Ok(Err(BleHostError::BleHost(Error::Att(code)))) => {
                        GattWriteOutcome::Rejected(code.to_u8())
                    }
                    _ => return Err(WRITE_UNCERTAIN),
                };
                session.complete_write(status);
            }
            Ok(())
        });
        poll_fn(|cx| {
            if let Poll::Ready(result) = send.as_mut().poll(cx) {
                return Poll::Ready(result);
            }
            let _ = receive.as_mut().poll(cx);
            Poll::Pending
        })
        .await
    });
    poll_fn(|cx| {
        if host.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(LINK_ENDED));
        }
        product.as_mut().poll(cx)
    })
    .await
}
