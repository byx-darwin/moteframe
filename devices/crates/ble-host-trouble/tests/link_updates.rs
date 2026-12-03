//! Downstream source-compatibility check for consumers that match every Host event.
use ble_host_trouble::{
    HostPacketPool,
    host::prelude::{ConnectionEvent, GattConnectionEvent},
};

fn connection_failure(event: &ConnectionEvent) -> Option<u8> {
    use ConnectionEvent as E;
    match event {
        E::PhyUpdateFailed { status } | E::ConnectionParamsUpdateFailed { status } => {
            Some(status.into_inner())
        }
        E::Disconnected { .. }
        | E::PhyUpdated { .. }
        | E::ConnectionParamsUpdated { .. }
        | E::SubratingParamsUpdated { .. }
        | E::DataLengthUpdated { .. }
        | E::FrameSpaceUpdated { .. }
        | E::ConnectionRateChanged { .. }
        | E::RequestConnectionParams(_) => None,
        #[cfg(feature = "smp")]
        E::PassKeyDisplay(_)
        | E::PassKeyConfirm(_)
        | E::PassKeyInput
        | E::PairingComplete { .. }
        | E::PairingFailed(_)
        | E::BondLost
        | E::Encrypted { .. }
        | E::OobRequest => None,
    }
}

fn gatt_failure(event: &GattConnectionEvent<'_, '_, HostPacketPool>) -> Option<u8> {
    use GattConnectionEvent as E;
    match event {
        E::PhyUpdateFailed { status } | E::ConnectionParamsUpdateFailed { status } => {
            Some(status.into_inner())
        }
        E::Disconnected { .. }
        | E::PhyUpdated { .. }
        | E::ConnectionParamsUpdated { .. }
        | E::SubratingParamsUpdated { .. }
        | E::DataLengthUpdated { .. }
        | E::FrameSpaceUpdated { .. }
        | E::ConnectionRateChanged { .. }
        | E::RequestConnectionParams(_)
        | E::Gatt { .. } => None,
        #[cfg(feature = "smp")]
        E::PassKeyDisplay(_)
        | E::PassKeyConfirm(_)
        | E::PassKeyInput
        | E::PairingComplete { .. }
        | E::PairingFailed(_)
        | E::BondLost
        | E::Encrypted { .. }
        | E::OobRequest => None,
    }
}

#[test]
fn both_event_streams_preserve_update_failure_status() {
    let collision = 0x23.into();
    let unsupported = 0x1a.into();
    assert_eq!(
        connection_failure(&ConnectionEvent::PhyUpdateFailed { status: collision }),
        Some(0x23)
    );
    assert_eq!(
        connection_failure(&ConnectionEvent::ConnectionParamsUpdateFailed {
            status: unsupported
        }),
        Some(0x1a)
    );
    assert_eq!(
        gatt_failure(&GattConnectionEvent::PhyUpdateFailed { status: collision }),
        Some(0x23)
    );
    assert_eq!(
        gatt_failure(&GattConnectionEvent::ConnectionParamsUpdateFailed {
            status: unsupported
        }),
        Some(0x1a)
    );
}
