//! Connection-scoped discovery of a caller-selected GATT endpoint.

use crate::{
    HostPacketPool,
    host::{
        Controller,
        prelude::{BleHostError, Characteristic, CharacteristicProp, Error, GattClient, Uuid},
    },
};
use core::fmt;

/// Service and characteristic to rediscover for each Central connection.
#[derive(Clone, Copy)]
pub struct GattEndpoint {
    service: Uuid,
    value: Uuid,
}

impl fmt::Debug for GattEndpoint {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format.debug_struct("GattEndpoint").finish_non_exhaustive()
    }
}

/// Stage that failed while resolving the endpoint.
#[derive(Debug)]
pub enum DiscoveryError<E> {
    /// No service could be resolved.
    Service(BleHostError<E>),
    /// No matching characteristic could be resolved.
    Characteristic(BleHostError<E>),
    /// The characteristic does not support Write Request and Notify.
    Properties,
}

impl<E> DiscoveryError<E> {
    pub(crate) fn into_host_error(self) -> BleHostError<E> {
        match self {
            Self::Service(error) | Self::Characteristic(error) => error,
            Self::Properties => Error::InvalidValue.into(),
        }
    }
}

impl GattEndpoint {
    /// Select the service and its writable, notifiable characteristic.
    #[must_use]
    pub const fn new(service: Uuid, value: Uuid) -> Self {
        Self { service, value }
    }

    /// Discover a writable and notifiable characteristic on this connection.
    /// Poll the Host runner and the client's receive task concurrently.
    ///
    /// # Errors
    /// Reports service discovery, characteristic discovery or property errors.
    pub async fn discover<C: Controller>(
        &self,
        client: &GattClient<'_, C, HostPacketPool, 1>,
    ) -> Result<Characteristic<[u8]>, DiscoveryError<C::Error>> {
        let services = client
            .services_by_uuid(&self.service)
            .await
            .map_err(DiscoveryError::Service)?;
        let service = services
            .first()
            .ok_or(DiscoveryError::Service(Error::InvalidValue.into()))?;
        let value: Characteristic<[u8]> = client
            .characteristic_by_uuid(service, &self.value)
            .await
            .map_err(DiscoveryError::Characteristic)?;
        if !value.props.any(&[CharacteristicProp::Write])
            || !value.props.any(&[CharacteristicProp::Notify])
        {
            return Err(DiscoveryError::Properties);
        }
        Ok(value)
    }
}
