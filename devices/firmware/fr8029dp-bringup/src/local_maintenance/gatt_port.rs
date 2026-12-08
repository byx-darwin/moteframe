use ble_host_trouble::central_client::GattEndpoint;
use core::{cell::Cell, fmt, num::NonZeroU16};

const VALUE_BYTES: usize = 20;

/// Product GATT endpoint and upper bounds for connecting and ATT operations.
#[derive(Clone, Copy, Debug)]
pub struct CentralGatt {
    /// Service and characteristic to discover on this connection.
    pub endpoint: GattEndpoint,
    /// Maximum time for the connection to open, in milliseconds.
    pub connect_ms: NonZeroU16,
    /// Maximum time for discovery and subscription, and for each write.
    pub operation_ms: NonZeroU16,
}

/// An owned characteristic value for the legacy 23-byte ATT MTU.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct GattValue {
    bytes: [u8; VALUE_BYTES],
    len: u8,
}

impl fmt::Debug for GattValue {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("GattValue")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl GattValue {
    fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut value = [0; VALUE_BYTES];
        value.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(Self {
            bytes: value,
            len: u8::try_from(bytes.len()).ok()?,
        })
    }

    /// Bytes of this characteristic value.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// Status of the optional product GATT session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GattState {
    /// The client has no usable session.
    Closed,
    /// Connection, discovery or notification subscription is underway.
    Opening,
    /// The selected characteristic is ready for the product.
    Ready,
}

/// Observation of the last local write request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GattWriteOutcome {
    /// The session has not requested a write.
    Idle,
    /// The request awaits delivery or its ATT response.
    Pending,
    /// The peer returned a successful ATT Write Response.
    Acknowledged,
    /// The peer returned this ATT error.
    Rejected(u8),
    /// The session ended before giving the request to the Host.
    Cancelled,
    /// The write was handed to the Host and its outcome must be reconciled.
    Uncertain,
}

/// Local refusal to queue a write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GattWriteError {
    /// The characteristic is not ready or the session is closing.
    Unavailable,
    /// One write already awaits submission or a response.
    Busy,
    /// The value exceeds the 20-byte legacy payload limit.
    TooLong,
}

/// One open session, one outstanding write and two ordered notifications.
/// The product callback and the GATT runner use this port on the same lane.
#[derive(Debug)]
pub struct GattPort {
    state: Cell<GattState>,
    queued: Cell<Option<GattValue>>,
    outcome: Cell<GattWriteOutcome>,
    notifications: [Cell<Option<GattValue>>; 2],
    dropped: Cell<u32>,
    closing: Cell<bool>,
}

impl Default for GattPort {
    fn default() -> Self {
        Self::new()
    }
}

impl GattPort {
    /// Create a closed port.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Cell::new(GattState::Closed),
            queued: Cell::new(None),
            outcome: Cell::new(GattWriteOutcome::Idle),
            notifications: [const { Cell::new(None) }; 2],
            dropped: Cell::new(0),
            closing: Cell::new(false),
        }
    }

    /// Begin a new link if the previous session has released the port.
    #[must_use]
    pub fn start(&self) -> Option<GattSession<'_>> {
        if self.state() != GattState::Closed {
            return None;
        }
        self.queued.set(None);
        self.dropped.set(0);
        self.closing.set(false);
        self.outcome.set(GattWriteOutcome::Idle);
        self.state.set(GattState::Opening);
        Some(GattSession(self))
    }

    /// Observe the current session.
    #[must_use]
    pub fn state(&self) -> GattState {
        self.state.get()
    }

    /// Copy one value into the write slot.
    /// # Errors
    /// Returns an error for an unavailable session, a pending write or an
    /// oversized value.
    pub fn queue_write(&self, bytes: &[u8]) -> Result<(), GattWriteError> {
        if self.state() != GattState::Ready || self.closing.get() {
            return Err(GattWriteError::Unavailable);
        }
        if self.write_outcome() == GattWriteOutcome::Pending {
            return Err(GattWriteError::Busy);
        }
        let value = GattValue::from_slice(bytes).ok_or(GattWriteError::TooLong)?;
        self.queued.set(Some(value));
        self.outcome.set(GattWriteOutcome::Pending);
        Ok(())
    }

    /// Observe the last write result, preserved when the session closes.
    #[must_use]
    pub fn write_outcome(&self) -> GattWriteOutcome {
        self.outcome.get()
    }

    /// Consume the oldest pending notification from this session.
    #[must_use]
    pub fn take_notification(&self) -> Option<GattValue> {
        let [oldest, next] = &self.notifications;
        oldest.replace(next.take())
    }

    /// Count notifications rejected because this port was full or the value was oversized.
    #[must_use]
    pub fn dropped_notifications(&self) -> u32 {
        self.dropped.get()
    }

    /// Ask the runner to close the session after any in-flight write resolves.
    pub fn request_close(&self) {
        self.closing.set(true);
    }
}

/// Guard for a single session, including cancellation during role handoff.
#[derive(Debug)]
pub struct GattSession<'a>(&'a GattPort);

impl GattSession<'_> {
    /// Mark the characteristic ready after discovery and subscription.
    pub fn ready(&self) {
        self.0.state.set(GattState::Ready);
    }

    /// Observe whether the product requested a graceful close.
    #[must_use]
    pub fn should_close(&self) -> bool {
        self.0.closing.get()
    }

    /// Hand the queued write to the Host. Call only from the foreground sender.
    #[must_use]
    pub fn take_write(&self) -> Option<GattValue> {
        if self.should_close() {
            return None;
        }
        self.0.queued.take()
    }

    /// Publish the ATT response for the in-flight write.
    pub fn complete_write(&self, result: GattWriteOutcome) {
        self.0.outcome.set(result);
    }

    /// Deliver a full notification. When both slots are occupied, drop the incoming value.
    pub fn receive(&self, bytes: &[u8]) {
        if let Some(value) = GattValue::from_slice(bytes)
            && let Some(slot) = self
                .0
                .notifications
                .iter()
                .find(|slot| slot.get().is_none())
        {
            slot.set(Some(value));
            return;
        }
        self.0.dropped.set(self.0.dropped.get().saturating_add(1));
    }
}

impl Drop for GattSession<'_> {
    fn drop(&mut self) {
        let unsent = self.0.queued.take().is_some();
        if self.0.write_outcome() == GattWriteOutcome::Pending {
            self.0.outcome.set(if unsent {
                GattWriteOutcome::Cancelled
            } else {
                GattWriteOutcome::Uncertain
            });
        }
        for slot in &self.0.notifications {
            slot.set(None);
        }
        self.0.state.set(GattState::Closed);
    }
}
