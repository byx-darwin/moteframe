//! Unprovisioned rev2 GATT bench service. Test UUIDs and D belong to this profile.
//! The radio image contains neither a credential nor the public offline test key.
use crate::gatt::GattError;
use ble_host_trouble::host::{
    att::{AttClient, AttReq},
    prelude::{
        AttErrorCode, AttributeTable, Characteristic, CharacteristicProp, GattConnection,
        GattConnectionEvent, GattEvent, PacketPool, Service,
    },
};
use embassy_sync::blocking_mutex::raw::RawMutex;
use moteframe_wearable_protocol::{Authenticator, Session, Status};

const BASE: u128 = 0x2f80_29f0_7ff7_48b0_a64e_d6eb_c735_b251;
const fn uuid(id: u128) -> [u8; 16] {
    (BASE + (id << 96)).to_le_bytes()
}

struct Unprovisioned;
impl Authenticator for Unprovisioned {
    fn challenge(&mut self) -> Result<[u8; 16], Status> {
        Err(Status::Unavailable)
    }
    fn verify(&mut self, _: &[u8; 16], _: &[u8; 16], _: &[u8; 16]) -> Result<(), Status> {
        Err(Status::Unavailable)
    }
}

pub(crate) struct Profile {
    write: u16,
    control: Characteristic<[u8]>,
    data: Characteristic<[u8]>,
}

impl Profile {
    pub(crate) fn add<M: RawMutex, const N: usize>(table: &mut AttributeTable<'_, M, N>) -> Self {
        let mut service = table.add_service(Service::new(uuid(0)));
        let write = service
            .add_characteristic_small(uuid(1), [CharacteristicProp::Write], 0_u8)
            .build()
            .handle;
        let control = service
            .add_characteristic_small(uuid(2), [CharacteristicProp::Notify], 0_u8)
            .build()
            .to_raw();
        let data = service
            .add_characteristic_small(uuid(3), [CharacteristicProp::Notify], 0_u8)
            .build()
            .to_raw();
        service.build();
        Self {
            write,
            control,
            data,
        }
    }

    pub(crate) async fn handle<'stack, 'server, P: PacketPool>(
        &self,
        connection: &GattConnection<'_, '_, P>,
        session: &mut Session,
        event: GattConnectionEvent<'stack, 'server, P>,
    ) -> Result<Option<GattConnectionEvent<'stack, 'server, P>>, GattError> {
        let GattConnectionEvent::Gatt {
            event: GattEvent::Write(write),
        } = event
        else {
            return Ok(Some(event));
        };
        let AttClient::Request(AttReq::Write { handle, data }) = write.payload().incoming() else {
            // Commands and queued writes are discarded by the existing request-only boundary.
            return Ok(Some(GattConnectionEvent::Gatt {
                event: GattEvent::Write(write),
            }));
        };
        let encrypted = connection
            .raw()
            .security_level()
            .is_ok_and(|level| level.encrypted());
        let subscribed = self.control.should_notify(connection);
        session.set_link(encrypted, subscribed);
        if handle == self.write {
            // Never store proof bytes in an attribute. The Session drops writes on
            // an unencrypted or unsubscribed link, including a restored CCCD.
            let response = session.control(
                embassy_time::Instant::now().as_millis(),
                data,
                &mut Unprovisioned,
                |_, _, _, _, _| Err(Status::Unavailable),
            );
            write
                .accept_unprocessed()
                .map_err(GattError::Host)?
                .send()
                .await;
            if let Some(response) = response {
                self.control
                    .notify_raw(connection, response.as_bytes(), false)
                    .await
                    .map_err(GattError::Host)?;
            }
        } else if Some(handle) == self.control.cccd_handle || Some(handle) == self.data.cccd_handle
        {
            let reply = match data {
                [1, 0]
                    if Some(handle) == self.data.cccd_handle
                        && session.installation().is_none() =>
                {
                    write.reject(AttErrorCode::INSUFFICIENT_AUTHORISATION)
                }
                [0 | 1, 0] => {
                    // Apply the revocation before accepting this CCCD write.
                    if Some(handle) == self.control.cccd_handle && data == [0, 0] {
                        session.set_link(encrypted, false);
                    }
                    write.accept()
                }
                _ => write.reject(AttErrorCode::VALUE_NOT_ALLOWED),
            };
            reply.map_err(GattError::Host)?.send().await;
        } else {
            return Ok(Some(GattConnectionEvent::Gatt {
                event: GattEvent::Write(write),
            }));
        }
        Ok(None)
    }
}
