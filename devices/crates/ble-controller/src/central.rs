//! Single-peer LE 1M initiation configuration at the HCI/radio boundary.
use crate::{AdvertisingData, ConnectionParameters, InvalidParameters, Peer, RandomAddress};
use bt_hci::param::{Error as Status, LeAdvEventKind};

/// An LE 1M legacy scan on the primary advertising channels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ScanRequest {
    /// Local static-random address used for active scan requests.
    pub local: RandomAddress,
    /// Interval in 0.625 ms units.
    pub interval: u16,
    /// Receive window in 0.625 ms units.
    pub window: u16,
    /// Whether the radio should send scan requests to scannable advertisers.
    pub active: bool,
    /// Whether the backend must filter duplicate reports for this session.
    pub filter_duplicates: bool,
}

impl core::fmt::Debug for ScanRequest {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScanRequest")
            .field("interval", &self.interval)
            .field("window", &self.window)
            .field("active", &self.active)
            .field("filter_duplicates", &self.filter_duplicates)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ScanParameters {
    interval: u16,
    window: u16,
    active: bool,
}

impl ScanParameters {
    pub(crate) fn decode(p: [u8; 7]) -> Result<Self, Status> {
        let interval = u16::from_le_bytes([p[1], p[2]]);
        let window = u16::from_le_bytes([p[3], p[4]]);
        if p[0] > 1 || p[5] > 3 || p[6] > 3 || !valid_scan_window(interval, window) {
            return Err(Status::INVALID_HCI_PARAMETERS);
        }
        if p[5] != 1 || p[6] != 0 {
            return Err(Status::UNSUPPORTED);
        }
        Ok(Self {
            interval,
            window,
            active: p[0] == 1,
        })
    }

    pub(crate) const fn request(
        self,
        local: RandomAddress,
        filter_duplicates: bool,
    ) -> ScanRequest {
        ScanRequest {
            local,
            interval: self.interval,
            window: self.window,
            active: self.active,
            filter_duplicates,
        }
    }
}

fn valid_scan_window(interval: u16, window: u16) -> bool {
    (4..=0x4000).contains(&interval) && (4..=interval).contains(&window)
}

/// One complete legacy advertising report from the radio.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ScanReport {
    kind: LeAdvEventKind,
    peer: Peer,
    data: AdvertisingData,
    rssi: i8,
}

impl core::fmt::Debug for ScanReport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScanReport")
            .field("kind", &self.kind)
            .field("len", &self.data.as_slice().len())
            .field("rssi", &self.rssi)
            .finish_non_exhaustive()
    }
}

impl ScanReport {
    /// Build a report from the peer, event type, payload and RSSI in dBm.
    /// # Errors
    /// Rejects RSSI outside -127 through 20 except 127 (unknown).
    /// Directed advertising does not carry an advertising payload.
    pub fn new(
        kind: LeAdvEventKind,
        peer: Peer,
        data: AdvertisingData,
        rssi: i8,
    ) -> Result<Self, InvalidParameters> {
        if (!(-127..=20).contains(&rssi) && rssi != 127)
            || (kind == LeAdvEventKind::AdvDirectInd && !data.as_slice().is_empty())
        {
            return Err(InvalidParameters);
        }
        Ok(Self {
            kind,
            peer,
            data,
            rssi,
        })
    }

    pub(crate) fn encode(self, payload: &mut [u8; 43]) -> usize {
        let data = self.data.as_slice();
        payload[..4].copy_from_slice(&[2, 1, self.kind as u8, u8::from(self.peer.is_random())]);
        payload[4..10].copy_from_slice(&self.peer.address());
        payload[10] = u8::try_from(data.len()).unwrap_or(0);
        payload[11..11 + data.len()].copy_from_slice(data);
        payload[11 + data.len()] = self.rssi.to_le_bytes()[0];
        12 + data.len()
    }
}

/// A validated legacy create-connection request for one explicitly addressed peer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Initiation {
    /// Local static-random address.
    pub local: RandomAddress,
    /// Remote public or random address in Bluetooth byte order.
    pub peer: Peer,
    /// Scan interval in 0.625 ms units.
    pub scan_interval: u16,
    /// Scan window in 0.625 ms units.
    pub scan_window: u16,
    /// Minimum connection interval in 1.25 ms units.
    pub min_interval: u16,
    /// Maximum interval, peripheral latency and supervision timeout.
    pub parameters: ConnectionParameters,
    /// Minimum expected connection event length in 0.625 ms units.
    pub min_event_length: u16,
    /// Maximum expected connection event length in 0.625 ms units.
    pub max_event_length: u16,
}

impl core::fmt::Debug for Initiation {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Initiation")
            .field("scan_interval", &self.scan_interval)
            .field("scan_window", &self.scan_window)
            .field("parameters", &self.parameters)
            .finish_non_exhaustive()
    }
}

impl Initiation {
    pub(crate) fn decode(bytes: &[u8], local: Option<RandomAddress>) -> Result<Self, Status> {
        let p: &[u8; 25] = bytes
            .try_into()
            .map_err(|_| Status::INVALID_HCI_PARAMETERS)?;
        let word = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
        if p[4] > 1 || p[5] > 3 || p[12] > 3 {
            return Err(Status::INVALID_HCI_PARAMETERS);
        }
        if p[4] != 0 || p[5] > 1 || p[12] != 1 {
            return Err(Status::UNSUPPORTED);
        }
        let scan_interval = word(0);
        let scan_window = word(2);
        let min_interval = word(13);
        let parameters = ConnectionParameters::new(word(15), word(17), word(19))
            .map_err(|_| Status::INVALID_HCI_PARAMETERS)?;
        let min_event_length = word(21);
        let max_event_length = word(23);
        if !valid_scan_window(scan_interval, scan_window)
            || !(6..=parameters.interval()).contains(&min_interval)
            || min_event_length > max_event_length
        {
            return Err(Status::INVALID_HCI_PARAMETERS);
        }
        Ok(Self {
            local: local.ok_or(Status::CMD_DISALLOWED)?,
            peer: Peer::new([p[6], p[7], p[8], p[9], p[10], p[11]], p[5] == 1),
            scan_interval,
            scan_window,
            min_interval,
            parameters,
            min_event_length,
            max_event_length,
        })
    }

    pub(crate) fn matches(self, peer: Peer, parameters: ConnectionParameters) -> bool {
        self.peer == peer
            && (self.min_interval..=self.parameters.interval()).contains(&parameters.interval())
            && parameters.latency() == self.parameters.latency()
            && parameters.timeout() == self.parameters.timeout()
    }
}
