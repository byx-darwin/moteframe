//! Bounded portable link state and acknowledgement accounting.
use crate::{
    Advertisement, ConnectionParameters, FrameKind, LinkBackend, LinkEvent, LinkFrame, Peer,
    TxAdmission,
};

#[cfg(any(not(feature = "data-length"), feature = "central"))]
use crate::OwnedQueue;
#[cfg(feature = "data-length")]
use crate::dle_queues::{EventQueue, TxFragment, TxQueue};
#[cfg(feature = "data-length")]
use crate::{
    DataLength, LengthResponseStatus,
    data_length::{LengthState, Procedure},
};
#[cfg(feature = "encryption")]
#[path = "encryption.rs"]
mod encryption;
#[cfg(feature = "encryption")]
use encryption::Encryption;
/// Bluetooth version identity supplied by the integrator, never a product service.
#[derive(Clone, Copy, Debug)]
pub struct Version {
    number: u8,
    company: u16,
    subversion: u16,
}
impl Version {
    /// Creates the identity used in an LL version response.
    #[must_use]
    pub const fn new(number: u8, company: u16, subversion: u16) -> Self {
        Self {
            number,
            company,
            subversion,
        }
    }
}
#[cfg(feature = "data-length")]
type EventFrame = ();
#[cfg(not(feature = "data-length"))]
type EventFrame = LinkFrame;
#[cfg(not(feature = "data-length"))]
const EVENT_CAPACITY: usize = 16 + cfg!(feature = "encryption") as usize;

/// A connection handle plus local generation, preventing stale queued work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionId {
    handle: u16,
    generation: u32,
    #[cfg(feature = "central")]
    role: crate::ConnectionRole,
}
impl ConnectionId {
    /// Local role established for this generation.
    #[must_use]
    pub const fn role(self) -> crate::ConnectionRole {
        #[cfg(feature = "central")]
        {
            self.role
        }
        #[cfg(not(feature = "central"))]
        {
            crate::ConnectionRole::Peripheral
        }
    }
    /// HCI handle for this active generation.
    #[must_use]
    pub const fn handle(self) -> u16 {
        self.handle
    }
}
/// Host-facing observations, before HCI encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerEvent<F = LinkFrame> {
    /// A connection became active in the role carried by its identity.
    Connected {
        /// Connection identity.
        id: ConnectionId,
        /// Peer identity.
        peer: Peer,
        /// Applied timing.
        parameters: ConnectionParameters,
    },
    /// A pending local initiation ended without a connection.
    #[cfg(feature = "central")]
    InitiationFailed(bt_hci::param::Error),
    /// An observation from the current legacy scan.
    #[cfg(feature = "central")]
    AdvertisingReport(crate::ScanReport),
    /// The remote requested encryption with the supplied HCI-order key reference.
    #[cfg(feature = "encryption")]
    LongTermKeyRequest {
        /// Connection requesting the key.
        id: ConnectionId,
        /// Eight random-number octets followed by the little-endian diversifier.
        reference: crate::LongTermKeyReference,
    },
    /// A fresh or refreshed cipher has completed its authenticated handshake.
    #[cfg(feature = "encryption")]
    EncryptionEnabled {
        /// Active, encrypted connection.
        id: ConnectionId,
        /// A previously encrypted link refreshed its session key.
        refresh: bool,
    },
    /// Host ACL fragment received from the active connection.
    Acl {
        /// Connection identity.
        id: ConnectionId,
        /// Complete owned link frame.
        frame: F,
    },
    /// Number of host ACL packets acknowledged, never FIFO admissions.
    Completed {
        /// Connection identity.
        id: ConnectionId,
        /// Completed host packet count.
        packets: u16,
    },
    /// Connection ended and all its queued work was invalidated.
    Disconnected {
        /// Connection identity.
        id: ConnectionId,
        /// HCI reason.
        reason: u8,
    },
    /// Negotiation changed effective data octets or times.
    #[cfg(feature = "data-length")]
    DataLengthChanged {
        /// Active connection identity.
        id: ConnectionId,
        /// Effective limits in peripheral order.
        limits: DataLength,
    },
    /// The PHY changed at the scheduled connection event.
    PhyUpdated {
        /// Active connection identity.
        id: ConnectionId,
        /// Peripheral transmit PHY, in HCI encoding.
        tx: u8,
        /// Peripheral receive PHY, in HCI encoding.
        rx: u8,
    },
    /// Hardware applied new parameters at the scheduled instant.
    ParametersUpdated {
        /// Connection identity.
        id: ConnectionId,
        /// Applied timing.
        parameters: ConnectionParameters,
    },
}
/// Controller failure; hardware uncertainty latches until reset succeeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerError<E> {
    /// Underlying backend failure.
    Backend(E),
    /// Successful reset is required.
    Faulted,
    /// Operation is invalid for the current state or connection.
    State,
    /// The backend does not implement the requested procedure.
    #[cfg(feature = "central")]
    Unsupported,
    /// Static storage or transmit tokens have been exhausted.
    Capacity,
    /// Unexpected or malformed link procedure.
    Protocol,
}
#[derive(Clone, Copy, Debug)]
#[cfg(not(feature = "data-length"))]
struct Pending {
    frame: LinkFrame,
    host: bool,
    terminate: bool,
}
#[derive(Clone, Copy, Debug)]
struct Inflight {
    token: u32,
    host: bool,
    terminate: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunState {
    Fresh,
    Ready,
    Advertising,
    #[cfg(feature = "central")]
    Scanning,
    #[cfg(feature = "central")]
    Initiating(crate::Initiation),
    // The Host must consume the old completion before starting the next request.
    #[cfg(feature = "central")]
    InitiationEnded,
    // An explicit role handoff must deliver the old link's final event first.
    #[cfg(any(feature = "central", feature = "att-write-receipt"))]
    HandoffEnded(ConnectionId),
    Faulted,
}
/// Serialized, single-connection Controller with four host ACL credits.
#[derive(Debug)]
pub struct Controller<B: LinkBackend> {
    backend: B,
    version: Version,
    state: RunState,
    connection: Option<ConnectionId>,
    generation: u32,
    next_handle: u16,
    token: u32,
    #[cfg(not(feature = "data-length"))]
    tx: OwnedQueue<Pending, 8>,
    #[cfg(feature = "data-length")]
    tx: TxQueue,
    #[cfg(not(feature = "data-length"))]
    events: OwnedQueue<ControllerEvent, EVENT_CAPACITY>,
    #[cfg(feature = "data-length")]
    events: EventQueue,
    #[cfg(feature = "central")]
    scan_reports: OwnedQueue<crate::ScanReport, 4>,
    inflight: Option<Inflight>,
    pending_acl: u8,
    #[cfg(feature = "att-write-receipt")]
    pub(crate) write_receipt: crate::att_write_receipt::ReceiptState,
    version_sent: bool,
    #[cfg(feature = "smp-trace")]
    smp_tx: crate::smp_trace::Fragments,
    #[cfg(feature = "smp-trace")]
    smp_rx: crate::smp_trace::Fragments,
    #[cfg(feature = "encryption")]
    encryption: Encryption,
    #[cfg(feature = "encryption")]
    pub(crate) ltk_masked: bool,
    #[cfg(feature = "data-length")]
    lengths: LengthState,
    #[cfg(feature = "data-length")]
    pub(crate) suggested_length: DataLength,
}
impl<B: LinkBackend> Controller<B> {
    /// Owns the backend; call reset before the first operation.
    #[must_use]
    pub const fn new(backend: B, version: Version) -> Self {
        Self {
            backend,
            version,
            state: RunState::Fresh,
            connection: None,
            generation: 0,
            next_handle: 1,
            token: 0,
            #[cfg(not(feature = "data-length"))]
            tx: OwnedQueue::new(),
            #[cfg(feature = "data-length")]
            tx: TxQueue::new(),
            #[cfg(not(feature = "data-length"))]
            events: OwnedQueue::new(),
            #[cfg(feature = "data-length")]
            events: EventQueue::new(),
            #[cfg(feature = "central")]
            scan_reports: OwnedQueue::new(),
            inflight: None,
            pending_acl: 0,
            #[cfg(feature = "att-write-receipt")]
            write_receipt: crate::att_write_receipt::ReceiptState::Idle,
            version_sent: false,
            #[cfg(feature = "smp-trace")]
            smp_tx: crate::smp_trace::Fragments::EMPTY,
            #[cfg(feature = "smp-trace")]
            smp_rx: crate::smp_trace::Fragments::EMPTY,
            #[cfg(feature = "encryption")]
            encryption: Encryption::new(),
            #[cfg(feature = "encryption")]
            ltk_masked: false,
            #[cfg(feature = "data-length")]
            lengths: LengthState::new(DataLength::MAX),
            #[cfg(feature = "data-length")]
            suggested_length: DataLength::MAX,
        }
    }
    pub(crate) const fn initialized(&self) -> bool {
        !matches!(self.state, RunState::Fresh)
    }
    #[cfg(any(feature = "central", feature = "external-wake"))]
    pub(crate) const fn faulted(&self) -> bool {
        matches!(self.state, RunState::Faulted)
    }
    #[cfg(any(feature = "central", feature = "external-wake"))]
    pub(crate) const fn has_events(&self) -> bool {
        #[cfg(feature = "central")]
        if !self.scan_reports.is_empty() {
            return true;
        }
        !self.events.is_empty()
    }
    #[cfg(any(feature = "central", feature = "external-wake"))]
    pub(crate) fn radio_quiet(&self) -> Result<bool, ControllerError<B::Error>> {
        if self.faulted() {
            return Err(ControllerError::Faulted);
        }
        Ok(self.state == RunState::Ready && self.connection.is_none() && !self.has_events())
    }
    #[cfg(feature = "external-wake")]
    pub(crate) const fn has_acl_room(&self) -> bool {
        self.pending_acl < 4 && !self.tx.is_full()
    }
    pub(crate) fn le_features(&self) -> [u8; 8] {
        let capable = u8::from(self.backend.supports_two_m());
        let dle = self.supports_data_length();
        #[cfg(feature = "encryption")]
        let cipher = u8::from(self.supports_encryption());
        #[cfg(not(feature = "encryption"))]
        let cipher = 0;
        [
            (capable | u8::from(dle)) << 3 | (u8::from(dle) << 5) | cipher,
            capable,
            0,
            0,
            0,
            0,
            0,
            0,
        ]
    }
    pub(crate) fn supports_data_length(&self) -> bool {
        cfg!(feature = "data-length")
            && self.backend.supports_data_length()
            && self.backend.data_length_clock().is_some()
    }

    /// Backend access for board scheduling; do not mutate active hardware outside this Controller.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }
    /// Active connection identity.
    #[must_use]
    pub const fn connection(&self) -> Option<ConnectionId> {
        self.connection
    }
    /// Whether advertising is currently active.
    #[must_use]
    pub const fn is_advertising(&self) -> bool {
        matches!(self.state, RunState::Advertising)
    }
    /// Host packets accepted but not yet acknowledged over the air.
    #[must_use]
    pub const fn pending_acl(&self) -> u8 {
        self.pending_acl
    }
    /// Removes the oldest link observation, then any queued advertising reports.
    pub fn next_event(&mut self) -> Option<ControllerEvent> {
        let event = self.events.pop();
        #[cfg(feature = "central")]
        if event.is_none() {
            return self
                .scan_reports
                .pop()
                .map(ControllerEvent::AdvertisingReport);
        }
        #[cfg(any(feature = "central", feature = "att-write-receipt"))]
        match (&self.state, &event) {
            #[cfg(feature = "central")]
            (RunState::InitiationEnded, Some(ControllerEvent::InitiationFailed(_))) => {
                self.state = RunState::Ready;
            }
            (RunState::HandoffEnded(retired), Some(ControllerEvent::Disconnected { id, .. }))
                if retired == id =>
            {
                self.state = RunState::Ready;
            }
            _ => {}
        }
        event
    }
    /// Resets hardware, state and queues, preserving monotonic transmit tokens.
    /// # Errors
    /// Returns a backend error or generation exhaustion and remains faulted.
    pub fn reset(&mut self) -> Result<(), ControllerError<B::Error>> {
        self.state = RunState::Faulted;
        self.backend.reset().map_err(ControllerError::Backend)?;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(ControllerError::Capacity)?;
        #[cfg(feature = "data-length")]
        {
            self.suggested_length = DataLength::MAX;
        }
        self.clear_link();
        self.events.clear();
        #[cfg(feature = "central")]
        self.scan_reports.clear();

        self.state = RunState::Ready;
        Ok(())
    }
    fn clear_link(&mut self) {
        self.connection = None;
        self.state = RunState::Ready;
        self.tx.clear();
        self.inflight = None;
        self.pending_acl = 0;
        #[cfg(feature = "att-write-receipt")]
        {
            self.write_receipt = crate::att_write_receipt::ReceiptState::Idle;
        }
        self.version_sent = false;
        #[cfg(feature = "smp-trace")]
        {
            self.smp_tx = crate::smp_trace::Fragments::EMPTY;
            self.smp_rx = crate::smp_trace::Fragments::EMPTY;
        }
        #[cfg(feature = "encryption")]
        {
            self.encryption = Encryption::new();
        }
        #[cfg(feature = "data-length")]
        {
            self.lengths = LengthState::new(self.suggested_length);
        }
    }
    pub(crate) fn check(&self) -> Result<(), ControllerError<B::Error>> {
        if self.state == RunState::Faulted {
            Err(ControllerError::Faulted)
        } else if self.state == RunState::Fresh {
            Err(ControllerError::State)
        } else {
            Ok(())
        }
    }
    #[cfg(feature = "central")]
    pub(crate) fn radio_procedure_pending(&self) -> bool {
        matches!(
            self.state,
            RunState::Scanning
                | RunState::Initiating(_)
                | RunState::InitiationEnded
                | RunState::HandoffEnded(_)
        )
    }

    #[cfg(feature = "central")]
    pub(crate) fn start_scan(
        &mut self,
        request: crate::ScanRequest,
    ) -> Result<(), ControllerError<B::Error>> {
        if self.state != RunState::Ready || self.connection.is_some() {
            return Err(ControllerError::State);
        }
        match self.backend.start_scan(&request) {
            Ok(true) => {
                self.state = RunState::Scanning;
                Ok(())
            }
            Ok(false) => Err(ControllerError::Unsupported),
            Err(error) => {
                self.state = RunState::Faulted;
                Err(ControllerError::Backend(error))
            }
        }
    }

    #[cfg(feature = "central")]
    pub(crate) fn stop_scan(&mut self) -> Result<(), ControllerError<B::Error>> {
        if self.state == RunState::Scanning {
            if let Err(error) = self.backend.stop_scan() {
                self.state = RunState::Faulted;
                return Err(ControllerError::Backend(error));
            }
            self.scan_reports.clear();
            self.state = RunState::Ready;
        }
        Ok(())
    }

    #[cfg(feature = "central")]
    fn central_link(&self) -> bool {
        self.connection
            .is_some_and(|id| id.role() == crate::ConnectionRole::Central)
    }

    #[cfg(feature = "central")]
    pub(crate) fn initiate(
        &mut self,
        request: crate::Initiation,
    ) -> Result<(), ControllerError<B::Error>> {
        if self.state != RunState::Ready || self.connection.is_some() {
            return Err(ControllerError::State);
        }
        match self.backend.initiate(&request) {
            Ok(true) => {
                self.state = RunState::Initiating(request);
                Ok(())
            }
            Ok(false) => Err(ControllerError::Unsupported),
            Err(error) => {
                self.state = RunState::Faulted;
                Err(ControllerError::Backend(error))
            }
        }
    }

    #[cfg(feature = "central")]
    pub(crate) fn cancel_initiation(&mut self) -> Result<(), ControllerError<B::Error>> {
        if !matches!(self.state, RunState::Initiating(_)) || self.normal_events_full() {
            return Err(ControllerError::State);
        }
        match self.backend.cancel_initiation() {
            Ok(true) => self.initiation_failed(bt_hci::param::Error::UNKNOWN_CONN_IDENTIFIER),
            Ok(false) => Err(ControllerError::State),
            Err(error) => {
                self.state = RunState::Faulted;
                Err(ControllerError::Backend(error))
            }
        }
    }

    #[cfg(any(feature = "central", feature = "att-write-receipt"))]
    pub(crate) fn retire_link_for_handoff(
        &mut self,
        role: crate::ConnectionRole,
    ) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        let Some(id) = self.connection else {
            return Ok(());
        };
        if id.role() != role {
            return Err(ControllerError::State);
        }
        if self.normal_events_full() {
            // Keep the link live until its disconnection event can be queued.
            return Err(ControllerError::Capacity);
        }
        self.end(0x16)?;
        self.state = RunState::HandoffEnded(id);
        Ok(())
    }

    #[cfg(feature = "central")]
    fn initiation_failed(
        &mut self,
        status: bt_hci::param::Error,
    ) -> Result<(), ControllerError<B::Error>> {
        if !matches!(self.state, RunState::Initiating(_)) {
            return Err(ControllerError::Protocol);
        }
        self.emit(ControllerEvent::InitiationFailed(status))?;
        self.state = RunState::InitiationEnded;
        Ok(())
    }

    /// Applies a complete advertiser configuration.
    /// # Errors
    /// Rejects active connections or a fault, and latches hardware failures.
    pub fn advertise(
        &mut self,
        advertisement: Advertisement,
    ) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        #[cfg(feature = "central")]
        if self.radio_procedure_pending() {
            return Err(ControllerError::State);
        }
        if self.connection.is_some() || self.is_advertising() {
            return Err(ControllerError::State);
        }
        if let Err(e) = self.backend.advertise(&advertisement) {
            self.state = RunState::Faulted;
            return Err(ControllerError::Backend(e));
        }
        self.state = RunState::Advertising;
        Ok(())
    }
    /// Stops advertising. It does not silently disconnect an active connection.
    /// # Errors
    /// Rejects connected/faulted states and latches hardware failures.
    pub fn stop_advertising(&mut self) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        #[cfg(feature = "central")]
        if self.radio_procedure_pending() {
            return Err(ControllerError::State);
        }
        if self.connection.is_some() {
            return Err(ControllerError::State);
        }
        if let Err(e) = self.backend.stop() {
            self.state = RunState::Faulted;
            return Err(ControllerError::Backend(e));
        }
        self.state = RunState::Ready;
        Ok(())
    }
    /// Accepts one host ACL fragment, retaining ownership through FIFO backpressure.
    /// # Errors
    /// Rejects stale handles, control PDUs, faults and exhausted host credits.
    pub fn send_acl(
        &mut self,
        id: ConnectionId,
        frame: LinkFrame,
    ) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        if self.connection != Some(id) || frame.kind() == FrameKind::Control {
            return Err(ControllerError::State);
        }
        if frame.payload().len() > 27 && !self.supports_data_length() {
            return Err(ControllerError::Protocol);
        }
        if self.pending_acl >= 4 {
            return Err(ControllerError::Capacity);
        }
        #[cfg(feature = "data-length")]
        self.tx
            .push_host(frame)
            .map_err(|_| ControllerError::Capacity)?;
        #[cfg(not(feature = "data-length"))]
        self.tx
            .push(Pending {
                frame,
                host: true,
                terminate: false,
            })
            .map_err(|_| ControllerError::Capacity)?;
        self.pending_acl += 1;
        #[cfg(feature = "att-write-receipt")]
        self.write_receipt.admitted(&frame, self.pending_acl);
        Ok(())
    }
    /// Queues link termination; completion waits for an actual peer ACK.
    /// # Errors
    /// Rejects stale state. A full FIFO yields its unsent entries to termination.
    pub fn disconnect(
        &mut self,
        id: ConnectionId,
        reason: u8,
    ) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        if self.connection != Some(id) {
            return Err(ControllerError::State);
        }
        #[cfg(feature = "att-write-receipt")]
        {
            // A requested termination can drop unsent packets without returning
            // Host credits. The receipt no longer has a live reply to supervise.
            self.write_receipt = crate::att_write_receipt::ReceiptState::Invalid;
        }
        #[cfg(feature = "encryption")]
        if self.encryption.busy() {
            return self.end(0x16);
        }
        if self.tx.is_full() {
            // The descriptor already in flight retains its token. Unsent ACLs
            // receive no completion credit and are retired with this connection.
            self.tx.clear();
        }
        self.control(&[2, reason], true)
    }
    fn emit(
        &mut self,
        event: ControllerEvent<EventFrame>,
    ) -> Result<(), ControllerError<B::Error>> {
        self.events
            .push(event)
            .map_err(|_| ControllerError::Capacity)
    }
    fn control(&mut self, bytes: &[u8], terminate: bool) -> Result<(), ControllerError<B::Error>> {
        #[cfg(feature = "data-length")]
        {
            self.tx
                .push_control(bytes, terminate)
                .map_err(|_| ControllerError::Capacity)
        }
        #[cfg(not(feature = "data-length"))]
        {
            let frame =
                LinkFrame::new(FrameKind::Control, bytes).map_err(|_| ControllerError::Protocol)?;
            self.tx
                .push(Pending {
                    frame,
                    host: false,
                    terminate,
                })
                .map_err(|_| ControllerError::Capacity)
        }
    }
    fn send_features(
        &mut self,
        opcode: u8,
        peer_first_octet: u8,
    ) -> Result<(), ControllerError<B::Error>> {
        let mut pdu = [0; 9];
        pdu[0] = opcode;
        pdu[1..].copy_from_slice(&self.le_features());
        pdu[1] &= peer_first_octet;
        self.control(&pdu, false)
    }

    #[cfg(feature = "data-length")]
    fn apply_length(&mut self) -> Result<(), ControllerError<B::Error>> {
        let limits = self.lengths.local.effective(self.lengths.peer);
        if limits != self.lengths.effective {
            self.lengths.effective = limits;
            self.backend.data_length_updated(limits);
            let id = self.connection.ok_or(ControllerError::State)?;
            self.emit(ControllerEvent::DataLengthChanged { id, limits })?;
        }
        Ok(())
    }

    #[cfg(feature = "data-length")]
    pub(crate) fn set_tx_length(
        &mut self,
        octets: u16,
        time: u16,
    ) -> Result<(), ControllerError<B::Error>> {
        if matches!(
            self.lengths.procedure,
            Procedure::Waiting(_) | Procedure::Unsupported
        ) {
            return Err(ControllerError::State);
        }
        self.lengths.local.tx_octets = octets;
        self.lengths.local.tx_time = time.min(DataLength::MAX.tx_time);
        self.lengths.procedure = Procedure::Wanted;
        Ok(())
    }

    #[cfg(feature = "data-length")]
    fn receive_length(
        &mut self,
        opcode: u8,
        bytes: &[u8],
    ) -> Result<(), ControllerError<B::Error>> {
        if opcode == 0x15
            && (bytes.len() != 8 || !matches!(self.lengths.procedure, Procedure::Waiting(_)))
        {
            return Ok(());
        }
        let Some(peer) = DataLength::from_peer(bytes) else {
            if opcode == 0x14 {
                return self.control(&[0x11, opcode, 0x1e], false);
            }
            self.lengths.procedure = Procedure::Idle;
            return Ok(());
        };
        if opcode == 0x14 {
            self.control(&self.lengths.local.control(0x15), false)?;
        }
        // A simultaneous remote request does not complete our outstanding request.
        if opcode == 0x15 || !matches!(self.lengths.procedure, Procedure::Waiting(_)) {
            self.lengths.procedure = Procedure::Idle;
        }
        self.lengths.peer = peer;
        self.apply_length()
    }

    #[cfg(feature = "data-length")]
    fn length_end_reason(&self, start: u32) -> Result<Option<u8>, ControllerError<B::Error>> {
        let arrival = match self
            .backend
            .length_response_status()
            .map_err(ControllerError::Backend)?
        {
            LengthResponseStatus::Disconnected(reason) => return Ok(Some(reason)),
            LengthResponseStatus::Received(time) => Some(time),
            LengthResponseStatus::Pending => self.backend.data_length_clock(),
        };
        Ok(arrival
            .filter(|&time| Self::length_elapsed(start, time) > Self::LENGTH_TIMEOUT)
            .map(|_| 0x22))
    }

    #[cfg(feature = "data-length")]
    fn received_length_end_reason(
        &self,
        payload: &[u8],
    ) -> Result<Option<u8>, ControllerError<B::Error>> {
        if let Procedure::Waiting(start) = self.lengths.procedure
            && let [opcode, parameter, ..] = payload
            && DataLength::is_response_header(*opcode, *parameter, payload.len())
        {
            return self.length_end_reason(start);
        }
        Ok(None)
    }

    fn receive_control(&mut self, payload: &[u8]) -> Result<(), ControllerError<B::Error>> {
        #[cfg(feature = "data-length")]
        if let Some(reason) = self.received_length_end_reason(payload)? {
            return self.end(reason);
        }
        #[cfg(feature = "central")]
        if self.central_link() {
            match payload {
                // The initial Central profile supports 1M and legacy data lengths.
                [0x0e, _, _, _, _, _, _, _, _] => {
                    return self.control(&[9, 0, 0, 0, 0, 0, 0, 0, 0], false);
                }
                [0x02 | 0x07 | 0x0c, ..] | [] => {}
                [opcode, ..] => return self.control(&[7, *opcode], false),
            }
        }
        self.receive_legacy_control(payload)
    }

    fn receive_legacy_control(&mut self, payload: &[u8]) -> Result<(), ControllerError<B::Error>> {
        match payload {
            [0x00, ..] if payload.len() == 12 => self
                .backend
                .connection_update(payload)
                .map_err(ControllerError::Backend),
            [0x01, ..] if payload.len() == 8 => self
                .backend
                .channel_map(payload)
                .map_err(ControllerError::Backend),
            [0x02, reason] => self.end(*reason),
            [
                opcode @ (0x08 | 0x09 | 0x0e),
                first,
                features,
                _,
                _,
                _,
                _,
                _,
                _,
            ] => {
                #[cfg(feature = "data-length")]
                if first & 0x20 == 0 && self.supports_data_length() {
                    self.lengths.procedure = Procedure::Unsupported;
                }
                self.backend.peer_two_m(features & 1 != 0);
                if *opcode == 0x09 {
                    Ok(())
                } else {
                    self.send_features(0x09, *first)
                }
            }
            #[cfg(feature = "data-length")]
            [opcode @ (0x14 | 0x15), bytes @ ..] if self.supports_data_length() => {
                self.receive_length(*opcode, bytes)
            }
            #[cfg(feature = "data-length")]
            [0x07, 0x14] | [0x11, 0x14, _] | [0x0d, _]
                if matches!(self.lengths.procedure, Procedure::Waiting(_)) =>
            {
                self.lengths.procedure = if matches!(payload, [0x07, _] | [0x11, _, 0x1a]) {
                    Procedure::Unsupported
                } else {
                    Procedure::Idle
                };
                Ok(())
            }
            [0x07, 0x16] if self.backend.supports_two_m() => {
                self.backend.phy_rejected();
                self.backend.peer_two_m(false);
                Ok(())
            }
            [0x16, tx, rx] if self.backend.supports_two_m() => {
                if tx.trailing_zeros() >= 3 || rx.trailing_zeros() >= 3 {
                    return self.control(&[0x11, 0x16, 0x1e], false);
                }
                let mask = self.backend.phy_response_mask();
                self.control(&[0x17, mask, mask], false)
            }
            [0x18, central_tx, peripheral_tx, lo, hi] if self.backend.supports_two_m() => {
                if self.backend.schedule_phy(
                    u16::from_le_bytes([*lo, *hi]),
                    *central_tx,
                    *peripheral_tx,
                ) {
                    Ok(())
                } else {
                    self.end(0x28)
                }
            }
            [0x11, 0x16, _] | [0x0d, _] if self.backend.supports_two_m() => {
                self.backend.phy_rejected();
                Ok(())
            }
            [0x0c, _, _, _, _, _] if !self.version_sent => {
                let company = self.version.company.to_le_bytes();
                let sub = self.version.subversion.to_le_bytes();
                self.control(
                    &[
                        0x0c,
                        self.version.number,
                        company[0],
                        company[1],
                        sub[0],
                        sub[1],
                    ],
                    false,
                )?;
                self.version_sent = true;
                Ok(())
            }
            [0x0c, _, _, _, _, _] | [0x07, _] => Ok(()),
            [0x00..=0x02 | 0x07..=0x09 | 0x0c | 0x0e, ..] | [] => Err(ControllerError::Protocol),
            [opcode, ..] => self.control(&[7, *opcode], false),
        }
    }
    fn end(&mut self, reason: u8) -> Result<(), ControllerError<B::Error>> {
        if let Some(id) = self.connection {
            #[cfg(feature = "encryption")]
            match reason {
                0x3d => self
                    .backend
                    .encryption_observed(crate::EncryptionObservation::MicFailure),
                0x22 if self.encryption.busy() => self
                    .backend
                    .encryption_observed(crate::EncryptionObservation::Timeout),
                _ => {}
            }
            if let Err(error) = self.backend.stop() {
                self.state = RunState::Faulted;
                return Err(ControllerError::Backend(error));
            }
            #[cfg(feature = "smp-trace")]
            self.backend
                .smp_observed(crate::SmpObservation::Disconnected(reason));
            self.clear_link();
            self.emit(ControllerEvent::Disconnected { id, reason })?;
        }
        Ok(())
    }
    fn establish(
        &mut self,
        peer: Peer,
        parameters: ConnectionParameters,
        role: crate::ConnectionRole,
    ) -> Result<(), ControllerError<B::Error>> {
        #[cfg(not(feature = "central"))]
        let _ = role;
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(ControllerError::Capacity)?;
        let id = ConnectionId {
            handle: self.next_handle,
            generation: self.generation,
            #[cfg(feature = "central")]
            role,
        };
        self.next_handle = if self.next_handle == 0x0eff {
            1
        } else {
            self.next_handle + 1
        };
        #[cfg(feature = "data-length")]
        if self.supports_data_length() {
            self.lengths = LengthState::new(self.suggested_length);
            #[cfg(feature = "central")]
            if role == crate::ConnectionRole::Central {
                self.lengths.procedure = Procedure::Unsupported;
            }
            self.backend.data_length_updated(DataLength::LEGACY);
        }
        self.connection = Some(id);
        self.state = RunState::Ready;
        self.emit(ControllerEvent::Connected {
            id,
            peer,
            parameters,
        })
    }
    fn observe(&mut self, event: &LinkEvent) -> Result<(), ControllerError<B::Error>> {
        match *event {
            LinkEvent::Connected(peer, parameters) => {
                if !self.is_advertising() || self.connection.is_some() {
                    return Err(ControllerError::Protocol);
                }
                self.establish(peer, parameters, crate::ConnectionRole::Peripheral)
            }
            #[cfg(feature = "central")]
            LinkEvent::CentralConnected(peer, parameters) => {
                if !matches!(self.state, RunState::Initiating(request) if request.matches(peer, parameters))
                {
                    return Err(ControllerError::Protocol);
                }
                self.establish(peer, parameters, crate::ConnectionRole::Central)
            }
            #[cfg(feature = "central")]
            LinkEvent::InitiationFailed(status) => self.initiation_failed(status),
            #[cfg(feature = "central")]
            LinkEvent::AdvertisingReport(report) => {
                if self.state == RunState::Scanning {
                    // Scan observations are lossy and cannot crowd out link events.
                    let _ = self.scan_reports.push(report);
                }
                Ok(())
            }
            LinkEvent::Acknowledged(token) => {
                if let Some(inflight) = self.inflight.filter(|i| i.token == token) {
                    self.inflight = None;
                    #[cfg(feature = "encryption")]
                    {
                        self.encryption_ack(token)?;
                        if self.connection.is_none() {
                            return Ok(());
                        }
                    }
                    if inflight.terminate {
                        return self.end(0x16);
                    }
                    if inflight.host {
                        let id = self.connection.ok_or(ControllerError::Protocol)?;
                        self.pending_acl = self
                            .pending_acl
                            .checked_sub(1)
                            .ok_or(ControllerError::Protocol)?;
                        self.emit(ControllerEvent::Completed { id, packets: 1 })?;
                        #[cfg(feature = "att-write-receipt")]
                        self.write_receipt.complete_host();
                    }
                }
                Ok(())
            }
            LinkEvent::Received(ref frame) => self.receive_frame(frame, false),
            #[cfg(feature = "encryption")]
            LinkEvent::Authenticated(ref frame) => self.receive_frame(frame, true),
            LinkEvent::Disconnected(reason) => self.end(reason),
            LinkEvent::PhyUpdated(tx, rx) => {
                if let Some(id) = self.connection {
                    self.emit(ControllerEvent::PhyUpdated { id, tx, rx })?;
                }
                Ok(())
            }
            LinkEvent::ParametersUpdated(parameters) => {
                if let Some(id) = self.connection {
                    self.emit(ControllerEvent::ParametersUpdated { id, parameters })?;
                }
                Ok(())
            }
        }
    }
    fn receive_frame(
        &mut self,
        frame: &LinkFrame,
        authenticated: bool,
    ) -> Result<(), ControllerError<B::Error>> {
        #[cfg(not(feature = "encryption"))]
        let _ = authenticated;
        #[cfg(feature = "encryption")]
        if self.connection.is_some() && self.receive_encryption(frame, authenticated)? {
            return Ok(());
        }
        if let Some(id) = self.connection {
            if frame.kind() == FrameKind::Control {
                match self.receive_control(frame.payload()) {
                    Err(ControllerError::Capacity) if self.tx.is_full() => {
                        // We cannot retain this mandatory reply. Stop only this
                        // link; advance reserved a Host event for its disconnect.
                        return self.end(0x16);
                    }
                    result => result?,
                }
            } else if !frame.payload().is_empty() {
                #[cfg(feature = "data-length")]
                if frame.payload().len() > usize::from(self.lengths.effective.rx_octets) {
                    return Err(ControllerError::Protocol);
                }
                #[cfg(feature = "data-length")]
                self.events
                    .push_acl(id, *frame)
                    .map_err(|_| ControllerError::Capacity)?;
                #[cfg(not(feature = "data-length"))]
                self.emit(ControllerEvent::Acl { id, frame: *frame })?;
                #[cfg(feature = "smp-trace")]
                if let Some(cmd) = self.smp_rx.observe(frame.kind(), frame.payload()) {
                    self.backend
                        .smp_observed(crate::SmpObservation::Received(cmd));
                }
            }
        }
        Ok(())
    }
    fn queue_local_control(&mut self) -> Result<(), ControllerError<B::Error>> {
        #[cfg(feature = "central")]
        if self.central_link() {
            return Ok(());
        }
        #[cfg(feature = "data-length")]
        if self.supports_data_length() && matches!(self.lengths.procedure, Procedure::Waiting(_)) {
            return Ok(());
        }
        if self.backend.take_feature_query() {
            return self.send_features(0x0e, 0xff);
        }
        #[cfg(feature = "data-length")]
        if self.supports_data_length() && self.lengths.procedure == Procedure::Wanted {
            return Ok(());
        }
        if let Some(mask) = self.backend.take_phy_request() {
            self.control(&[0x16, mask, mask], false)?;
        }
        Ok(())
    }
    #[cfg(feature = "data-length")]
    fn transmit_next(&mut self, fragment_limit: u8) -> Result<(), ControllerError<B::Error>> {
        let request_clock = (self.backend.supports_data_length()
            && self.lengths.procedure == Procedure::Wanted
            && self.tx.is_empty())
        .then(|| self.backend.data_length_clock())
        .flatten();
        let request;
        let fragment = if request_clock.is_some() {
            request = self.lengths.local.control(0x14);
            TxFragment::control(&request, false, false)
        } else if let Some(fragment) = self.tx.next(fragment_limit) {
            fragment
        } else {
            return Ok(());
        };
        let token = self.token.checked_add(1).ok_or(ControllerError::Capacity)?;
        if self
            .backend
            .transmit_payload(token, fragment.kind, fragment.more, fragment.payload)
            .map_err(ControllerError::Backend)?
            == TxAdmission::Committed
        {
            #[cfg(feature = "smp-trace")]
            if let Some(cmd) = self.smp_tx.observe(fragment.kind, fragment.payload) {
                self.backend
                    .smp_observed(crate::SmpObservation::Transmitted(cmd));
            }
            self.token = token;
            self.inflight = Some(Inflight {
                token,
                host: fragment.completes_host,
                terminate: fragment.terminate,
            });
            if let Some(start) = request_clock {
                self.lengths.procedure = Procedure::Waiting(start);
            } else {
                let consumed =
                    u8::try_from(fragment.payload.len()).map_err(|_| ControllerError::Protocol)?;
                self.tx.committed(fragment.completes_host, consumed);
            }
        }
        Ok(())
    }
    // The native clock wraps at 28 bits and ticks once per 312.5 µs.
    #[cfg(feature = "data-length")]
    const LENGTH_TIMEOUT: u32 = 128_000;

    #[cfg(feature = "data-length")]
    const fn length_elapsed(start: u32, sample: u32) -> u32 {
        sample.wrapping_sub(start) & 0x0fff_ffff
    }

    fn normal_events_full(&self) -> bool {
        #[cfg(not(feature = "data-length"))]
        {
            self.events.len() >= 16
        }
        #[cfg(feature = "data-length")]
        {
            self.events.is_full()
        }
    }

    fn advance(&mut self) -> Result<(), ControllerError<B::Error>> {
        // Leave room for the Host observation, including a local disconnect.
        #[cfg(feature = "data-length")]
        let mut event = LinkEvent::Disconnected(0);
        for _ in 0..8 {
            if self.normal_events_full() {
                #[cfg(feature = "data-length")]
                self.backend
                    .service_backpressure()
                    .map_err(ControllerError::Backend)?;
                break;
            }
            #[cfg(feature = "data-length")]
            if !self
                .backend
                .poll_into(&mut event)
                .map_err(ControllerError::Backend)?
            {
                break;
            }
            #[cfg(not(feature = "data-length"))]
            let Some(event) = self.backend.poll().map_err(ControllerError::Backend)? else {
                break;
            };
            self.observe(&event)?;
        }
        #[cfg(feature = "data-length")]
        if let Procedure::Waiting(start) = self.lengths.procedure
            && let Some(now) = self.backend.data_length_clock()
            && Self::length_elapsed(start, now) > Self::LENGTH_TIMEOUT
            && let Some(reason) = self.length_end_reason(start)?
        {
            return self.end(reason);
        }
        #[cfg(feature = "encryption")]
        if self.encryption.busy() {
            return self.drive_encryption();
        }
        if self.connection.is_some() && !self.tx.is_full() {
            self.queue_local_control()?;
        }
        if self.connection.is_none() || self.inflight.is_some() {
            return Ok(());
        }
        let fragment_limit = self.backend.max_acl_fragment_len();
        #[cfg(feature = "data-length")]
        let fragment_limit =
            fragment_limit.min(u8::try_from(self.lengths.effective.tx_octets).unwrap_or(27));
        #[cfg(feature = "data-length")]
        self.transmit_next(fragment_limit)?;
        #[cfg(not(feature = "data-length"))]
        {
            let has_queued_data = self.tx.len() > 1;
            if let Some(queued) = self.tx.front_mut() {
                let mut pending = *queued;
                let remainder = if queued.host {
                    pending.frame.split_off_acl(fragment_limit)
                } else {
                    None
                };
                pending.host &= remainder.is_none();
                let token = self.token.checked_add(1).ok_or(ControllerError::Capacity)?;
                let frame = pending
                    .frame
                    .with_more_data(has_queued_data || remainder.is_some());
                if self
                    .backend
                    .transmit(token, frame)
                    .map_err(ControllerError::Backend)?
                    == TxAdmission::Committed
                {
                    #[cfg(feature = "smp-trace")]
                    if let Some(cmd) = self.smp_tx.observe(frame.kind(), frame.payload()) {
                        self.backend
                            .smp_observed(crate::SmpObservation::Transmitted(cmd));
                    }
                    self.token = token;
                    // Retain the original Host credit on the last fragment. A
                    // Busy result leaves the original packet intact for retry.
                    if let Some(remainder) = remainder {
                        queued.frame = remainder;
                    } else {
                        self.tx.pop();
                    }
                    self.inflight = Some(Inflight {
                        token,
                        host: pending.host,
                        terminate: pending.terminate,
                    });
                }
            }
        }
        Ok(())
    }
    /// Services a bounded number of observations and at most one FIFO commit.
    /// # Errors
    /// Any backend/protocol uncertainty latches until successful reset.
    pub fn service(&mut self) -> Result<(), ControllerError<B::Error>> {
        self.check()?;
        if let Err(error) = self.advance() {
            #[cfg(feature = "encryption")]
            if self.state != RunState::Faulted && self.encryption.active() {
                return Err(self.cipher_access_failure(error));
            }
            self.state = RunState::Faulted;
            return Err(error);
        }
        Ok(())
    }
}
