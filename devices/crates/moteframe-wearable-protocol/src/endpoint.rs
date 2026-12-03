//! GATT routing. Allocate one endpoint per link. Pass live, stack-reported security and MTU.
use crate::{
    Authenticator, Frame, Session, Status,
    business::{self, BusinessBackend},
    history::{HistoryBackend, HistoryLink, HistorySession},
    raw::{RawSample, RawStream},
};

/// Additional product-specific privilege, bound to this installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// Optical raw sampling and data events.
    Factory,
    /// Installing a separately approved firmware image.
    Upgrade,
}
/// Independent outbound queues held by the GATT adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataQueue {
    /// Superseded history work for this connection.
    History,
    /// Samples from a stopped or revoked stream.
    Factory,
    /// All data for this link.
    All,
}
/// Board callbacks, preserving device-owned data across individual link lifetimes.
pub trait Product: BusinessBackend + HistoryBackend {
    /// Drop this connection's queued notifications, incomplete message, raw sampling
    /// and pending ATT work. Suspend the OTA receiver; preserve durable state.
    fn end_session(&mut self);
    /// Check current permission from trusted product policy.
    fn permitted(&self, _installation: &[u8; 16], _grant: Grant) -> bool {
        false
    }
    /// Physically enable or disable the optical stream. Failure must leave the old state.
    /// # Errors
    /// Returns Unsupported if the product has no compatible sensor.
    fn set_raw_sampling(&mut self, _enabled: bool) -> Result<(), Status> {
        Err(Status::Unsupported)
    }
    /// Always stop hardware sampling on teardown or revocation.
    fn stop_raw_sampling(&mut self);
    /// Cancel data notifications accepted by the adapter but not yet handed to this ATT link.
    /// A synchronous ordered transport with no application queue can implement an empty method.
    fn discard_queued_data(&mut self, queue: DataQueue);
}
/// Per-link transport capabilities. A newly connected product must call update with
/// the actual security, CCCDs, MTU and value limit before accepting any writes.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Link {
    /// Link-layer encryption confirmed by the BLE stack.
    pub encrypted: bool,
    /// Control Notify subscription active on this connection.
    pub control_notify: bool,
    /// Independent data Notify subscription active on this connection.
    pub data_notify: bool,
    /// Negotiated ATT MTU.
    pub att_mtu: u16,
    /// Smaller of the peer and local value capacities.
    pub value_limit: u16,
}
impl Link {
    fn capacity(self) -> u16 {
        self.att_mtu
            .saturating_sub(3)
            .min(self.value_limit)
            .min(244)
    }
}
/// Secured product endpoint. All callbacks operate on the same live connection.
#[derive(Debug, Default)]
pub struct Endpoint {
    session: Session,
    link: Link,
    history: HistorySession,
    raw: RawStream,
    #[cfg(feature = "archive")]
    archive: crate::archive::Archive,
}
impl Endpoint {
    /// Initially disconnected.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Whether the current encrypted, subscribed link has completed the App proof.
    #[must_use]
    pub fn authenticated(&self) -> bool {
        self.session.installation().is_some()
    }
    fn reset_operations(&mut self, board: &mut impl Product) {
        board.discard_queued_data(DataQueue::All);
        if self.raw.is_active() {
            board.stop_raw_sampling();
        }
        self.raw = RawStream::default();
        self.history = HistorySession::new();
        #[cfg(feature = "archive")]
        {
            self.archive = crate::archive::Archive::default();
        }
        board.end_session();
    }
    /// Apply stack events before routing inbound or outbound frames.
    pub fn update(&mut self, board: &mut impl Product, link: Link) {
        let ready = link.encrypted && link.control_notify && link.capacity() >= 20;
        if !ready {
            self.reset_operations(board);
        } else if !link.data_notify && self.link.data_notify {
            board.discard_queued_data(DataQueue::All);
            self.history.cancel_transfer();
            if self.raw.is_active() {
                board.stop_raw_sampling();
            }
            self.raw = RawStream::default();
        }
        self.session.set_link(ready, link.control_notify);
        self.link = link;
    }
    /// Discard all link-scoped work before a handle is reused.
    pub fn disconnect(&mut self, board: &mut impl Product) {
        self.update(board, Link::default());
    }
    fn history_link(&self) -> HistoryLink {
        HistoryLink {
            authenticated: self.session.installation().is_some(),
            subscribed: self.link.data_notify,
            att_mtu: self.link.att_mtu,
            implementation_limit: self.link.value_limit,
        }
    }
    /// Receive one control Write Request. Enqueue the business response on the control
    /// characteristic before data is eligible to send. On enqueue failure invalidate
    /// this session; the transport must disconnect before accepting more writes.
    /// # Errors
    /// Returns the control enqueue error. Invalid CRC or an insecure link is silent.
    pub fn control(
        &mut self,
        board: &mut impl Product,
        auth: &mut impl Authenticator,
        now: u64,
        value: &[u8],
        enqueue: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        if Frame::decode(value).is_some_and(|(g, c, _)| g == 0 && matches!(c, 1 | 2))
            && self.session.installation().is_some()
        {
            self.reset_operations(board);
        }
        let history_link = self.history_link();
        let reply = self
            .session
            .control(now, value, auth, |id, g, c, p, out| match (g, c) {
                (4, _) => {
                    let result = self.history.handle(board, history_link, c, p, out);
                    if result.is_ok() || (c != 1 && result == Err(Status::Expired)) {
                        board.discard_queued_data(DataQueue::History);
                    }
                    result
                }
                (3, 8) => {
                    if !board.permitted(id, Grant::Factory) {
                        if self.raw.is_active() {
                            board.stop_raw_sampling();
                            board.discard_queued_data(DataQueue::Factory);
                        }
                        self.raw = RawStream::default();
                        return Err(Status::Forbidden);
                    }
                    let enabled = match p {
                        [0] => false,
                        [1] => true,
                        _ => return Err(Status::Format),
                    };
                    if enabled && (!self.link.data_notify || self.link.capacity() < 20) {
                        return Err(Status::Unavailable);
                    }
                    if enabled != self.raw.is_active() {
                        board.set_raw_sampling(enabled)?;
                        if !enabled {
                            board.discard_queued_data(DataQueue::Factory);
                        }
                    }
                    self.raw.set_enabled(enabled, true, self.link.data_notify)?;
                    Ok(0)
                }
                _ => business::handle(board, id, g, c, p, out),
            });
        if let Some(frame) = reply
            && let Err(err) = enqueue(frame.as_bytes())
        {
            self.disconnect(board);
            return Err(err);
        }
        Ok(())
    }
    /// Enqueue the next history fragment or batch on the data characteristic.
    /// # Errors
    /// Returns a link, storage or enqueue error; backpressure leaves the cursor intact.
    pub fn next_history(
        &mut self,
        board: &mut impl Product,
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<bool, Status> {
        let link = self.history_link();
        let result = self.history.send_next(board, link, send);
        if result == Err(Status::Expired) {
            board.discard_queued_data(DataQueue::History);
        }
        result
    }
    /// Enqueue an ordinary unsolicited control event. For a manual measurement,
    /// supply the installation that owns M from the device's operation record.
    /// # Errors
    /// Returns Unauthenticated/Forbidden for an ineligible recipient, or a format/transport error.
    pub fn event(
        &self,
        owner: Option<&[u8; 16]>,
        group: u8,
        opcode: u8,
        payload: &[u8],
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        let id = self.session.installation().ok_or(Status::Unauthenticated)?;
        if group == 3 && opcode == 0x84 {
            return Err(Status::Forbidden);
        }
        business::validate_event(group, opcode, payload)?;
        let manual = group == 3
            && matches!(opcode, 0x81..=0x83)
            && payload.get(..4).is_some_and(|m| m != [0, 0, 0, 0]);
        if owner.is_some_and(|x| x != id) || (manual && owner != Some(id)) {
            return Err(Status::Forbidden);
        }
        send(Frame::new(group, opcode, payload)?.as_bytes())
    }
    /// Enqueue optical samples on the data channel and recheck factory permission.
    /// # Errors
    /// Returns an authorization, capacity or transport error.
    pub fn raw_samples(
        &mut self,
        board: &mut impl Product,
        samples: &[RawSample],
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        let id = self.session.installation().ok_or(Status::Unauthenticated)?;
        let eligible = board.permitted(id, Grant::Factory) && self.link.data_notify;
        if !eligible && self.raw.is_active() {
            board.stop_raw_sampling();
            board.discard_queued_data(DataQueue::Factory);
        }
        self.raw.send(eligible, self.link.capacity(), samples, send)
    }
    /// Check authorization and parse a dedicated OTA write before storage access.
    /// # Errors
    /// Rejects malformed values, a guest connection or a missing upgrade grant.
    pub fn ota<'a>(
        &self,
        board: &impl Product,
        value: &'a [u8],
    ) -> Result<crate::ota::OtaFrame<'a>, Status> {
        self.session
            .authorize_ota(value, self.link.capacity(), |id| {
                board.permitted(id, Grant::Upgrade)
            })
    }
}

#[cfg(feature = "archive")]
impl Endpoint {
    /// Cancel pending requests and a frozen view immediately when the owner
    /// changes archive grants. No change to factory or base history subscriptions.
    pub fn cancel_archive(&mut self) {
        self.archive = crate::archive::Archive::default();
    }

    /// Discard the current accepted archive command when its ATT Read is rejected before
    /// `archive_reply`. The command has not executed. The frozen view and a previously
    /// delivered `ACK_SCOPE` remain available so the peer can re-request the operation.
    pub fn discard_pending_archive_request(&mut self) {
        self.archive.discard_pending_request();
    }

    /// Accept a write to the optional archive extension on this encrypted,
    /// authenticated, subscribed link. Queue only its bounded request fields.
    /// # Errors
    /// Rejects insecure, busy, malformed or unauthorized requests before data access.
    pub fn archive_request(
        &mut self,
        source: &impl crate::archive::Source,
        raw: &[u8],
    ) -> Result<(), Status> {
        let who = self.session.installation().ok_or(Status::Unauthenticated)?;
        if self.link.capacity() < 20 {
            return Err(Status::Unavailable);
        }
        self.archive.request(source, who, raw)
    }

    /// Recheck the live grant, then hand at most one value directly to the current
    /// ATT bearer. The callback must complete handoff synchronously; on backpressure
    /// re-request the same operation. Discard the endpoint on physical handle reuse.
    /// # Errors
    /// Returns link, authorization or handoff failures; backend errors travel in replies.
    pub fn archive_reply(
        &mut self,
        source: &mut impl crate::archive::Source,
        send: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        let who = self.session.installation().ok_or(Status::Unauthenticated)?;
        if self.link.capacity() < 20 {
            return Err(Status::Unavailable);
        }
        self.archive
            .reply(source, who, usize::from(self.link.capacity()), send)
    }
}
