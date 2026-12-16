//! Shared Central interoperability check against a synthetic echo peripheral.

use crate::{
    HostPacketPool,
    central_client::GattEndpoint,
    host::{
        Controller,
        prelude::{BleHostError, CharacteristicProp, Connection, Error, GattClient, Stack, Uuid},
    },
};
use core::{
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    task::Poll,
};

const FIXTURE: &[u8; 8] = b"FR29READ";

/// Test peer service and characteristic UUIDs, in ATT byte order.
#[derive(Clone, Copy)]
pub struct GattEchoProfile {
    service: [u8; 16],
    value: [u8; 16],
}

/// Test exchange after a fresh discovery, read and subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoCheck {
    /// Verify a 20-byte echo and both notifications of a 27-byte response.
    Complete,
    /// Request and verify the first 20-byte fragment before disconnecting.
    FirstFragment,
}

impl fmt::Debug for GattEchoProfile {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("GattEchoProfile")
            .finish_non_exhaustive()
    }
}

impl GattEchoProfile {
    /// Select the advertised service and its readable, writable, notifiable value.
    #[must_use]
    pub const fn new(service: [u8; 16], value: [u8; 16]) -> Self {
        Self { service, value }
    }

    /// Check the 128-bit service UUID lists in legacy advertising data.
    ///
    /// A zero length ends the meaningful data. The caller filters for a
    /// connectable event and selects the peer address separately.
    #[must_use]
    pub fn matches_advertisement(&self, mut data: &[u8]) -> bool {
        while let Some((&len, fields)) = data.split_first() {
            if len == 0 {
                break;
            }
            let Some((field, rest)) = fields.split_at_checked(usize::from(len)) else {
                break;
            };
            if let Some((0x06 | 0x07, uuids)) = field.split_first() {
                let (uuids, remainder) = uuids.as_chunks::<16>();
                if remainder.is_empty() && uuids.contains(&self.service) {
                    return true;
                }
            }
            data = rest;
        }
        false
    }

    /// On a fresh link, discover the service, read `FR29READ`, subscribe and verify replies.
    ///
    /// Sends one 20-byte write and checks its echo. Then sends the two-byte
    /// request `[0xa1, sequence]` and checks the resulting 20- and 7-byte
    /// notifications in order. The caller polls the Host runner concurrently,
    /// sets a deadline, and owns disconnect and reconnect. All subscriptions
    /// and handles belong to this invocation and are dropped with the future.
    ///
    /// # Errors
    /// Reports Host or ATT failures, a missing service, missing characteristic
    /// properties, unexpected data, or disconnection.
    pub async fn exchange<C: Controller>(
        &self,
        stack: &Stack<'_, C, HostPacketPool>,
        link: &Connection<'_, HostPacketPool>,
        sequence: u8,
    ) -> Result<(), BleHostError<C::Error>> {
        self.exchange_with(stack, link, sequence, EchoCheck::Complete)
            .await
    }

    /// Discover, verify exactly eight bytes (`FR29READ`) and subscribe on this link.
    ///
    /// `FirstFragment` sends `[0xa2, sequence]` and verifies the 20-byte
    /// notification. The caller can then disconnect and use a new sequence
    /// to verify a full response on a fresh connection. The caller drives
    /// the Host runner and sets a deadline for each exchange.
    ///
    /// # Errors
    /// Reports Host or ATT failures, failed discovery or subscription,
    /// unexpected data, or disconnection.
    pub async fn exchange_with<C: Controller>(
        &self,
        stack: &Stack<'_, C, HostPacketPool>,
        link: &Connection<'_, HostPacketPool>,
        sequence: u8,
        check: EchoCheck,
    ) -> Result<(), BleHostError<C::Error>> {
        let client = GattClient::<_, _, 1>::new(stack, link).await?;
        let mut task = pin!(client.task());
        let mut round = pin!(async {
            let value = GattEndpoint::new(Uuid::new_long(self.service), Uuid::new_long(self.value))
                .discover(&client)
                .await
                .map_err(crate::central_client::DiscoveryError::into_host_error)?;
            if !value.props.any(&[CharacteristicProp::Read]) {
                return Err(Error::InvalidValue.into());
            }
            // TrouBLE returns the copied length. Leave one extra byte to
            // distinguish the exact fixture from a longer value with this prefix.
            let mut readback = [0; FIXTURE.len() + 1];
            let len = client.read_characteristic(&value, &mut readback).await?;
            if readback.get(..len) != Some(FIXTURE.as_slice()) {
                return Err(Error::InvalidValue.into());
            }
            let mut notifications = client.subscribe(&value, false).await?;
            let expected: [u8; 27] =
                core::array::from_fn(|offset| sequence.wrapping_add(offset.to_le_bytes()[0]));
            let (request, reply) = match check {
                EchoCheck::Complete => {
                    client.write_characteristic(&value, &expected[..20]).await?;
                    if notifications.next().await.as_ref() != &expected[..20] {
                        return Err(Error::InvalidValue.into());
                    }
                    (0xa1, expected.as_slice())
                }
                EchoCheck::FirstFragment => (0xa2, &expected[..20]),
            };
            client
                .write_characteristic(&value, &[request, sequence][..])
                .await?;
            for part in reply.chunks(20) {
                if notifications.next().await.as_ref() != part {
                    return Err(Error::InvalidValue.into());
                }
            }
            Ok(())
        });
        poll_fn(|cx| {
            if let Poll::Ready(result) = task.as_mut().poll(cx) {
                return Poll::Ready(Err(result.err().unwrap_or(Error::Disconnected.into())));
            }
            round.as_mut().poll(cx)
        })
        .await
    }
}
