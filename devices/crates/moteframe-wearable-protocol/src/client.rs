//! App control-channel state. Bind this instance to one device and BLE connection.
use crate::{Frame, Status, device_proof};
use core::fmt;
/// A matching control result or an interleaved event. Borrowed values exclude the CRC.
pub enum Incoming<'a> {
    /// Device supplied a challenge; the caller should write this proof using ATT Write Request.
    SendProof(Frame),
    /// Authentication succeeded on this connection.
    Authenticated,
    /// Successful matching command with its response data.
    Reply(u8, u8, &'a [u8]),
    /// Matching command was refused by the device.
    Rejected(Status),
    /// An interleaved event; the outstanding request remains pending.
    Event(u8, u8, &'a [u8]),
}
impl fmt::Debug for Incoming<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SendProof(_) => "SendProof",
            Self::Authenticated => "Authenticated",
            Self::Reply(..) => "Reply",
            Self::Rejected(_) => "Rejected",
            Self::Event(..) => "Event",
        })
    }
}
struct Waiting {
    request: Frame,
    sent: u64,
}
/// Single outstanding control request. On timeout abandon the connection before reusing the client.
#[derive(Default)]
pub struct ControlClient {
    ready: bool,
    waiting: Option<Waiting>,
    installation: Option<[u8; 16]>,
    expired: bool,
    raw_enabled: bool,
    device: Option<[u8; 6]>,
}
impl fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlClient")
            .field("authenticated", &self.ready)
            .finish_non_exhaustive()
    }
}
impl ControlClient {
    /// Clear identity and pending replies after disconnect or loss of encryption.
    pub fn disconnected(&mut self) {
        *self = Self::default();
    }
    /// Start authorization after secure connection and successful control subscription.
    /// # Errors
    /// Returns Conflict if a request is outstanding or the connection timed out.
    pub fn start(
        &mut self,
        device: [u8; 6],
        installation: [u8; 16],
        now: u64,
    ) -> Result<Frame, Status> {
        if self.expired || self.waiting.is_some() {
            return Err(Status::Conflict);
        }
        self.ready = false;
        self.raw_enabled = false;
        self.device = Some(device);
        self.installation = Some(installation);
        self.queue(0, 1, &installation, now)
    }
    fn queue(
        &mut self,
        group: u8,
        command: u8,
        parameters: &[u8],
        now: u64,
    ) -> Result<Frame, Status> {
        let f = Frame::new(group, command, parameters)?;
        self.waiting = Some(Waiting {
            request: f.clone(),
            sent: now,
        });
        Ok(f)
    }
    /// Build an ordinary command using its documented parameters.
    /// # Errors
    /// Rejects guest use, invalid control opcodes or multiple outstanding writes.
    pub fn request(
        &mut self,
        group: u8,
        command: u8,
        parameters: &[u8],
        now: u64,
    ) -> Result<Frame, Status> {
        if !self.ready {
            return Err(Status::Unauthenticated);
        }
        if self.waiting.is_some() {
            return Err(Status::Conflict);
        }
        if !(1..=5).contains(&group) || !(1..0x80).contains(&command) {
            return Err(Status::Format);
        }
        self.queue(group, command, parameters, now)
    }
    /// Mark the link unusable after 5 seconds without its matching control reply.
    pub fn timed_out(&mut self, now: u64) -> bool {
        if self
            .waiting
            .as_ref()
            .is_some_and(|w| now.checked_sub(w.sent).is_none_or(|d| d >= 5000))
        {
            self.disconnected();
            self.expired = true;
        }
        self.expired
    }
    /// Match a notification to the outstanding request. Supply the installation credential for the device bound by start.
    /// Ignores corrupt, stale and unrelated notifications.
    pub fn receive<'a>(
        &mut self,
        value: &'a [u8],
        now: u64,
        credential: &[u8; 16],
    ) -> Option<Incoming<'a>> {
        if self.timed_out(now) {
            return None;
        }
        let (group, command, parameters) = Frame::decode(value)?;
        if command >= 0x80 {
            return (self.ready
                && !(group == 3 && command == 0x84)
                && crate::business::validate_event(group, command, parameters).is_ok())
            .then_some(Incoming::Event(group, command, parameters));
        }
        let waiting = self.waiting.as_ref()?;
        let (expected_group, expected_cmd, request) = Frame::decode(waiting.request.as_bytes())?;
        if (expected_group, expected_cmd) != (group, command) {
            return None;
        }
        let (&status, data) = parameters.split_first()?;
        if status != 0 {
            let error = Status::from_wire(status)?;
            if !data.is_empty() {
                return None;
            }
            if (group, command) == (3, 8)
                && matches!(error, Status::Forbidden | Status::Unauthenticated)
            {
                self.raw_enabled = false;
            }
            self.waiting = None;
            if group == 0 || error == Status::Unauthenticated {
                self.ready = false;
                self.raw_enabled = false;
                self.installation = None;
            }
            return Some(Incoming::Rejected(error));
        }
        match (group, command) {
            (0, 1) => {
                let installation = self.installation?;
                let proof = device_proof(
                    credential,
                    &self.device?,
                    &installation,
                    data.try_into().ok()?,
                );
                self.queue(0, 2, &proof, now).ok().map(Incoming::SendProof)
            }
            (0, 2) => {
                if !data.is_empty() {
                    return None;
                }
                self.waiting = None;
                self.ready = true;
                Some(Incoming::Authenticated)
            }
            _ => {
                crate::business::validate_reply(group, command, request, data).ok()?;
                if (group, command) == (1, 1)
                    && data.get(5..11) != self.device.as_ref().map(<[u8; 6]>::as_slice)
                {
                    return None;
                }
                if (group, command) == (3, 8) {
                    self.raw_enabled = request == [1];
                }
                self.waiting = None;
                Some(Incoming::Reply(group, command, data))
            }
        }
    }
    /// Clear the App's local factory stream authorization when data CCCD is disabled.
    pub fn data_unsubscribed(&mut self) {
        self.raw_enabled = false;
    }
    /// Decode a factory notification only on a subscribed link after a successful
    /// start command. Use the negotiated GATT value limit, including its CRC.
    /// # Errors
    /// Returns Unauthenticated, Forbidden or Format for an ineligible frame.
    pub fn raw_data<'a>(
        &mut self,
        subscribed: bool,
        now: u64,
        limit: u16,
        value: &'a [u8],
    ) -> Result<crate::raw::RawBatch<'a>, Status> {
        if !subscribed {
            self.data_unsubscribed();
        }
        if self.timed_out(now) || !self.ready {
            return Err(Status::Unauthenticated);
        }
        if !self.raw_enabled {
            return Err(Status::Forbidden);
        }
        crate::raw::RawBatch::decode(value, limit)
    }
    /// Route a notification received on the separate data characteristic to the active
    /// history pass after checking this link's identity and subscription.
    /// # Errors
    /// Returns Unauthenticated on link loss, Conflict for a different device, or the
    /// history sink's transactional error. Send any returned retry through the control path.
    pub fn history_data(
        &mut self,
        subscribed: bool,
        now: u64,
        value: &[u8],
        pass: &mut crate::history::client::HistoryClient,
        sink: &mut impl crate::history::client::HistorySink,
    ) -> Result<Option<Frame>, Status> {
        if self.timed_out(now) || !self.ready {
            return Err(Status::Unauthenticated);
        }
        if !subscribed {
            return Err(Status::Unavailable);
        }
        if Some(pass.checkpoint().device) != self.device {
            return Err(Status::Conflict);
        }
        pass.data(now, value, sink)
    }
}

/// Durable App storage. Atomically reserve a strictly increasing nonzero measurement
/// number for this installation (across process restarts and concurrent requests).
/// The next credential is provisioned when this sequence is exhausted.
pub trait MeasurementNumbers {
    /// # Errors
    /// Returns Conflict when all numbers were used, or Unavailable on storage failure.
    fn reserve_next(&mut self, installation: &[u8; 16]) -> Result<core::num::NonZeroU32, Status>;
}
impl ControlClient {
    /// Start a new user-initiated manual measurement. Keep the returned number for
    /// reconnect queries; reserve another only for a new user action.
    /// # Errors
    /// Returns an auth, state, argument, or durable number-allocation error.
    pub fn start_measurement(
        &mut self,
        metric: u8,
        action: u8,
        now: u64,
        numbers: &mut impl MeasurementNumbers,
    ) -> Result<(u32, Frame), Status> {
        if !self.ready {
            return Err(Status::Unauthenticated);
        }
        if self.waiting.is_some() {
            return Err(Status::Conflict);
        }
        if crate::business::metric_len(metric).is_none() || !matches!(action, 1 | 2) {
            return Err(Status::Format);
        }
        let id = numbers
            .reserve_next(self.installation.as_ref().ok_or(Status::Unauthenticated)?)?
            .get();
        let mut args = [0; 6];
        args[0] = metric;
        args[1] = action;
        args[2..].copy_from_slice(&id.to_le_bytes());
        Ok((id, self.request(3, 1, &args, now)?))
    }
}
