//! Contract for a backend that owns radio timing and SN/NESN acknowledgement.
use crate::{
    AdvertisingData, AdvertisingParameters, ConnectionParameters, LinkFrame, RandomAddress,
};

/// Peer identity in Bluetooth byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    address: [u8; 6],
    random: bool,
}
impl Peer {
    /// Captures the address and its public/static-random type.
    #[must_use]
    pub const fn new(address: [u8; 6], random: bool) -> Self {
        Self { address, random }
    }
    /// Address bytes.
    #[must_use]
    pub const fn address(self) -> [u8; 6] {
        self.address
    }
    /// Whether the address type is random.
    #[must_use]
    pub const fn is_random(self) -> bool {
        self.random
    }
}
/// Complete owned configuration for one connectable legacy advertiser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advertisement {
    /// Advertiser identity.
    pub address: RandomAddress,
    /// Interval and primary channels.
    pub parameters: AdvertisingParameters,
    /// Advertising data.
    pub data: AdvertisingData,
    /// Scan response data.
    pub scan_response: AdvertisingData,
}
impl Advertisement {
    /// Combines previously validated standard parameters.
    #[must_use]
    pub const fn new(
        address: RandomAddress,
        parameters: AdvertisingParameters,
        data: AdvertisingData,
        scan_response: AdvertisingData,
    ) -> Self {
        Self {
            address,
            parameters,
            data,
            scan_response,
        }
    }
}
/// Hardware FIFO admission, distinct from acknowledgement over the air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxAdmission {
    /// No bytes were committed; ownership remains with the Controller.
    Busy,
    /// Backend owns the packet until exactly one matching ACK or disconnect.
    Committed,
}
/// Ordered backend observations with owned payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Transfers ownership directly to the polling caller without an allocator"
)]
pub enum LinkEvent {
    /// Hardware accepted an incoming connection while advertising (local Peripheral).
    Connected(Peer, ConnectionParameters),
    /// Hardware completed the outstanding direct initiation (local Central).
    #[cfg(feature = "central")]
    CentralConnected(Peer, ConnectionParameters),
    /// The outstanding initiation ended without establishing a link.
    #[cfg(feature = "central")]
    InitiationFailed(bt_hci::param::Error),
    /// A legacy advertising PDU received during an active scan session.
    #[cfg(feature = "central")]
    AdvertisingReport(crate::ScanReport),
    /// Newly received data; duplicates must have been removed by the backend.
    Received(LinkFrame),
    /// Newly received nonempty plaintext whose link-layer MIC the backend verified.
    /// Report an acknowledgement from this radio exchange before its received data.
    #[cfg(feature = "encryption")]
    Authenticated(LinkFrame),
    /// Previously committed transmit token acknowledged by the peer.
    Acknowledged(u32),
    /// Hardware connection has stopped, with an HCI reason code.
    Disconnected(u8),
    /// An incoming update actually reached its instant and took effect.
    ParametersUpdated(ConnectionParameters),
    /// Effective TX and RX PHYs, in peripheral order and HCI encoding.
    PhyUpdated(u8, u8),
}
/// Radio evidence available before a length response can be delivered to the Host.
#[cfg(feature = "data-length")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthResponseStatus {
    /// No matching receipt is buffered.
    Pending,
    /// Native RX timestamp of the matching response or rejection.
    Received(u32),
    /// The radio has already ended this link and queued its disconnect reason.
    Disconnected(u8),
}
/// The ten HCI little-endian octets (Rand and EDIV) identifying a requested LTK.
#[cfg(feature = "encryption")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LongTermKeyReference(pub(crate) [u8; 10]);
#[cfg(feature = "encryption")]
impl LongTermKeyReference {
    /// Eight random-number octets followed by the two-byte diversifier.
    #[must_use]
    pub const fn as_le_bytes(&self) -> &[u8; 10] {
        &self.0
    }
}
#[cfg(feature = "encryption")]
impl core::fmt::Debug for LongTermKeyReference {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LongTermKeyReference")
            .finish_non_exhaustive()
    }
}
/// Non-secret evidence points for peripheral encryption diagnostics.
#[cfg(feature = "encryption")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EncryptionObservation {
    /// A new, well-formed encryption request was accepted.
    Request = 0,
    /// Radio-verified central start response matched the outstanding request.
    PeerVerified = 1,
    /// The peer acknowledged the encrypted peripheral start response.
    FinalAck = 2,
    /// The HCI transport delivered an enabled or refreshed key event to the Host.
    EnabledEvent = 3,
    /// The link ended with reason 0x3D.
    MicFailure = 4,
    /// An encryption procedure timed out.
    Timeout = 5,
}
/// Atomic cipher transition associated with one control descriptor.
#[cfg(feature = "encryption")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionTransition {
    /// Send clear `LL_START_ENC_REQ`; accept only MIC-verified nonempty responses.
    StartReceive,
    /// Send encrypted `LL_START_ENC_RSP`; encrypt subsequent nonempty transmissions.
    StartTransmit,
    /// Send encrypted `LL_PAUSE_ENC_RSP`; expect a clear `LL_PAUSE_ENC_RSP`.
    PauseReceive,
    /// Send clear `LL_ENC_RSP` after the pause handshake; stop using the old TX key.
    PauseTransmit,
}
/// Radio backend with hardware-assisted timing, retransmission and SN/NESN.
///
/// A radio-only chip needs an additional software link engine implementing this
/// contract. Methods are serialized by the caller. No temporary FIFO pointers
/// escape. Failure after partial hardware access must return an error, not Busy.
/// The backend must discard old IRQ/status observations on reset and disconnect.
/// IRQ integrations must also wake the HCI reader after publishing observations.
pub trait LinkBackend: core::fmt::Debug {
    /// Hardware or access error.
    type Error: core::fmt::Debug;

    /// Conservative time until the next submission deadline, in microseconds.
    /// Returns zero when this backend cannot grant a synchronous work window.
    fn work_window_us(&mut self) -> u32 {
        0
    }
    /// Conservative foreground budget before the next advertising submission.
    /// Return zero while an event is submitted, a connection is forming, or the
    /// backend cannot establish a deadline. This window is for board I/O.
    #[cfg(feature = "external-wake")]
    fn advertising_work_window_us(&mut self) -> u32 {
        0
    }
    /// Receive only completed SMP command metadata and the local HCI disconnect reason.
    #[cfg(feature = "smp-trace")]
    fn smp_observed(&mut self, _event: crate::SmpObservation) {}
    /// Observe a milestone without disclosing keys, identifiers, or payloads.
    #[cfg(feature = "encryption")]
    fn encryption_observed(&mut self, _event: EncryptionObservation) {}
    /// Implements LE peripheral encryption, key refresh, secure randomness, and a
    /// native clock. Reset and stop must erase session material and cipher state.
    #[cfg(feature = "encryption")]
    fn supports_encryption(&self) -> bool {
        false
    }
    /// Fills all bytes from a cryptographically secure source, including when idle.
    /// # Errors
    /// Report entropy-source failures. Return false if unsupported.
    #[cfg(feature = "encryption")]
    fn fill_random(&mut self, _bytes: &mut [u8]) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Stages a session key and IV in Bluetooth least-significant-octet-first order.
    /// # Errors
    /// Report a device failure; false indicates this operation is unavailable.
    #[cfg(feature = "encryption")]
    fn install_session_key(
        &mut self,
        _key_le: &[u8; 16],
        _iv_le: &[u8; 8],
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Atomically commits the descriptor and cipher change. Retransmissions retain
    /// the original mode, counter and bytes. Busy leaves both directions untouched.
    /// # Errors
    /// Report any partially programmed or ambiguous state as a device failure.
    #[cfg(feature = "encryption")]
    fn transmit_encryption_control(
        &mut self,
        _token: u32,
        _frame: LinkFrame,
        _transition: EncryptionTransition,
    ) -> Result<TxAdmission, Self::Error> {
        Ok(TxAdmission::Busy)
    }
    /// Preferred maximum outgoing ACL payload per radio packet.
    ///
    /// The Controller splits longer packets into link-layer fragments, with
    /// a minimum limit of four bytes for the first L2CAP header. This does
    /// not change the Host ACL buffer size or the receive limit.
    fn max_acl_fragment_len(&self) -> u8 {
        27
    }
    /// Whether the backend implements 251-octet TX, RX and negotiated airtime.
    /// The Controller enables DLE when this is true and
    /// [`data_length_clock`](Self::data_length_clock) supplies a clock.
    fn supports_data_length(&self) -> bool {
        false
    }
    /// Latest native Bluetooth clock sample (28-bit, one tick per 312.5 µs).
    /// DLE backends return a clock even while idle and refresh it during radio
    /// service. Without a clock the Controller cannot time local LL procedures.
    fn data_length_clock(&self) -> Option<u32> {
        None
    }
    /// Native RX timestamp of the first length response or matching rejection for
    /// the last committed local length request. Buffered DLE backends must expose
    /// it before Host delivery, including under RX backpressure, and retain it
    /// through dequeue. Reset it on the next request and on link teardown.
    /// Synchronous backends without an RX backlog can use the delivery clock.
    #[cfg(feature = "data-length")]
    fn data_length_response_clock(&self) -> Option<u32> {
        None
    }
    /// Inspect the current link without consuming its queued events. Buffered
    /// backends can surface a completed disconnect even while Host RX is full.
    /// # Errors
    /// Return the backend error when the RX descriptor cannot be inspected.
    #[cfg(feature = "data-length")]
    fn length_response_status(&self) -> Result<LengthResponseStatus, Self::Error> {
        Ok(self.data_length_response_clock().map_or(
            LengthResponseStatus::Pending,
            LengthResponseStatus::Received,
        ))
    }
    /// Apply the effective limits in peripheral order to future radio PDUs.
    fn data_length_updated(&mut self, _limits: crate::DataLength) {}
    /// Optional peripheral PHY procedure support; legacy backends remain 1M-only.
    fn supports_two_m(&self) -> bool {
        false
    }
    /// Record the remote LE 2M capability.
    fn peer_two_m(&mut self, _supported: bool) {}
    /// Preferred TX and RX mask in a response to the central.
    fn phy_response_mask(&mut self) -> u8 {
        1
    }
    /// Request one feature exchange if this central has not supplied its capabilities.
    fn take_feature_query(&mut self) -> bool {
        false
    }
    /// Poll the next local PHY preference when control queue space is available.
    fn take_phy_request(&mut self) -> Option<u8> {
        None
    }
    /// Record the rejection of a pending local PHY procedure.
    fn phy_rejected(&mut self) {}
    /// Stage the indicated PHYs for the specified connection event.
    fn schedule_phy(&mut self, _instant: u16, _central_tx: u8, _peripheral_tx: u8) -> bool {
        false
    }
    /// Resets hardware and discards pending status and tokens.
    /// # Errors
    /// Returns any hardware failure; successful reset is required after a fault.
    fn reset(&mut self) -> Result<(), Self::Error>;
    /// Starts advertising with all parameters applied atomically or faults.
    /// # Errors
    /// Returns invalid/unsupported hardware configuration or access failures.
    fn advertise(&mut self, advertisement: &Advertisement) -> Result<(), Self::Error>;
    /// Starts a direct LE 1M initiation. Return false without side effects when
    /// unsupported. On acceptance, report exactly one completion unless canceled.
    /// An attempt that does not find the peer must end within a bounded backend
    /// deadline and report `InitiationFailed`.
    /// # Errors
    /// Report hardware failures, including any partially applied configuration.
    #[cfg(feature = "central")]
    fn initiate(&mut self, _request: &crate::Initiation) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Cancels the pending initiation and discards its observations. Return false
    /// if a completion won the race; that completion must remain available to poll.
    /// # Errors
    /// Report any ambiguous cancellation or access failure.
    #[cfg(feature = "central")]
    fn cancel_initiation(&mut self) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Begin one unfiltered legacy scan. Return false without side effects when
    /// the backend cannot meet the requested options. Reports are delivered via
    /// polling and may be dropped under backpressure.
    /// # Errors
    /// Report access failures, including partial configuration.
    #[cfg(feature = "central")]
    fn start_scan(&mut self, _request: &crate::ScanRequest) -> Result<bool, Self::Error> {
        Ok(false)
    }
    /// Stop the scan and scrub pending scan observations before returning.
    /// # Errors
    /// Report access failures or an ambiguous stop.
    #[cfg(feature = "central")]
    fn stop_scan(&mut self) -> Result<(), Self::Error> {
        self.stop()
    }
    /// Stops radio activity and discards prior connection status and tokens.
    /// # Errors
    /// Returns a hardware access failure.
    fn stop(&mut self) -> Result<(), Self::Error>;
    /// Returns one ordered observation without exposing register representations.
    /// # Errors
    /// Returns access, malformed radio data or lost/ambiguous status errors.
    fn poll(&mut self) -> Result<Option<LinkEvent>, Self::Error>;
    /// Advances radio timing without handing an observation to a saturated Host.
    /// Queued observations remain backend-owned until the controller polls again.
    /// Interrupt-driven backends with autonomous scheduling need no additional work.
    /// # Errors
    /// Returns a hardware or scheduling failure.
    #[cfg(feature = "data-length")]
    fn service_backpressure(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    /// Fills caller-owned storage, allowing packet RAM to be copied without a second frame.
    /// # Errors
    /// Returns the same hardware and protocol errors as [`Self::poll`].
    #[cfg(feature = "data-length")]
    fn poll_into(&mut self, out: &mut LinkEvent) -> Result<bool, Self::Error> {
        if let Some(event) = self.poll()? {
            *out = event;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    /// Tries one FIFO commit. An ACK must carry this token, including across reset.
    /// # Errors
    /// Returns partial-commit or hardware failures; Busy means nothing was written.
    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, Self::Error>;
    /// Commits validated borrowed bytes. On success the backend owns a copy until ACK.
    /// # Errors
    /// Returns the same failures as [`Self::transmit`].
    #[cfg(feature = "data-length")]
    fn transmit_payload(
        &mut self,
        token: u32,
        kind: crate::FrameKind,
        more_data: bool,
        payload: &[u8],
    ) -> Result<TxAdmission, Self::Error> {
        let Ok(frame) = LinkFrame::new(kind, payload) else {
            return Ok(TxAdmission::Busy);
        };
        self.transmit(token, frame.with_more_data(more_data))
    }
    /// Validates and schedules the complete LL connection update indication.
    /// # Errors
    /// Returns unsupported timing, invalid instant or access failures.
    fn connection_update(&mut self, indication: &[u8]) -> Result<(), Self::Error>;
    /// Validates and schedules the complete LL channel map indication.
    /// # Errors
    /// Returns invalid map/instant or access failures.
    fn channel_map(&mut self, indication: &[u8]) -> Result<(), Self::Error>;
}
