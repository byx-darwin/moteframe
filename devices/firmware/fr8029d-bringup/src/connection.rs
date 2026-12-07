//! FR8029D receive-window selection over the shared `FR802x` link records.

#[cfg(feature = "ble-gatt-dle")]
pub use fr8029d_chip::radio::connection::DataAirtime;
#[cfg(feature = "ble-central-radio-records")]
pub use fr8029d_chip::radio::connection::{CentralDataEvent, CentralDataLink, CentralLinkRecords};
pub use fr8029d_chip::radio::connection::{ConnectError, ConnectionEvent, PacketTime};

/// Use the wider board-trial receive window for the Mac SRAM probe and the
/// short-packet MIC1 `FreeRTOS` XIP image.
pub const WIDE_RECEIVE_WINDOW: bool = cfg!(any(
    all(
        feature = "ble-gatt-mac-probe",
        not(feature = "ble-gatt-xip")
    ),
    all(
        feature = "mic1-acquisition",
        feature = "ble-gatt-freertos",
        feature = "ble-gatt-xip",
        not(feature = "ble-gatt-dle")
    )
));

/// Link parameters with the receive window selected by the firmware profile.
pub type ConnectionRequest =
    fr8029d_chip::radio::connection::ConnectionRequest<WIDE_RECEIVE_WINDOW>;
/// Connection update with the receive window selected by the firmware profile.
pub type ConnectionUpdate = fr8029d_chip::radio::connection::ConnectionUpdate<WIDE_RECEIVE_WINDOW>;

#[cfg(all(test, feature = "ble-gatt-mac-probe", not(feature = "ble-gatt-xip")))]
mod mac_probe_tests {
    use super::{ConnectionRequest, PacketTime};

    #[test]
    fn mac_probe_listens_around_the_expected_next_anchor() {
        let anchor = PacketTime {
            coarse: 1024,
            fine_countdown: PacketTime::FINE_AT_BOUNDARY,
        };
        let request = ConnectionRequest {
            initiator: [0; 6],
            initiator_random: false,
            access_address: 0x9a32_8370,
            crc_init: 0,
            window_size: 2,
            window_offset: 0,
            interval: 24,
            latency: 0,
            supervision_timeout: 100,
            channel_map: [0xff, 0xff, 0xff, 0xff, 0x1f],
            hop: 11,
            sca: 1,
        };
        // At 30 ms with 750 ppm combined drift, each 1.024 ms guard and
        // the 14 us tail require 1054 two-microsecond units.
        assert_eq!(request.event_after(anchor, 1).receive_window, 1054);
    }
}
