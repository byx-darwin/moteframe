use super::{CentralGatt, GattPort};
use ble_controller::{Peer, RandomAddress};
use core::{cell::RefCell, fmt, num::NonZeroU16};
use fr8029dp_chip::radio::TrialRequest;

/// Why a locally selected Central attempt could not be queued.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralRequestError {
    /// The previous attempt is running, or a Central role change is underway.
    Busy,
    /// A validated attempt is already queued for the next handoff.
    Queued,
    /// The peer or its address type is inadmissible.
    Peer,
    /// The radio encoder rejected the supplied connection seed.
    LinkParameters,
}

/// The currently selected peer and vetted radio parameters for one attempt.
pub struct CentralAttempt {
    request: TrialRequest,
    peer: Peer,
    delay: NonZeroU16,
    profile: Option<CentralGatt>,
}

impl fmt::Debug for CentralAttempt {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("CentralAttempt")
            .finish_non_exhaustive()
    }
}

impl CentralAttempt {
    /// Optional product GATT session for this attempt.
    #[must_use]
    pub const fn profile(&self) -> Option<CentralGatt> {
        self.profile
    }

    /// Transfer the validated parameters to the sole Central radio owner.
    #[must_use]
    pub fn into_parts(self) -> (TrialRequest, Peer, NonZeroU16) {
        (self.request, self.peer, self.delay)
    }
}

/// One pending attempt owned by the shared foreground runner.
pub struct CentralRequests {
    local: [u8; 6],
    pending: RefCell<Option<CentralAttempt>>,
    gatt: GattPort,
}

impl fmt::Debug for CentralRequests {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format
            .debug_struct("CentralRequests")
            .finish_non_exhaustive()
    }
}

impl CentralRequests {
    /// Set the local identity used by both the BLE Host and the radio.
    #[must_use]
    pub const fn new(local: [u8; 6]) -> Self {
        Self {
            local,
            pending: RefCell::new(None),
            gatt: GattPort::new(),
        }
    }

    pub(super) fn queue(
        &self,
        peer: Peer,
        delay: NonZeroU16,
        seed: [u8; 7],
        profile: Option<CentralGatt>,
    ) -> Result<(), CentralRequestError> {
        let mut pending = self.pending.borrow_mut();
        if pending.is_some() {
            return Err(CentralRequestError::Queued);
        }
        let addr = peer.address();
        if addr == [0xff; 6] || (peer.is_random() && RandomAddress::new(addr).is_err()) {
            return Err(CentralRequestError::Peer);
        }
        let [aa0, aa1, aa2, aa3, crc0, crc1, crc2] = seed;
        let request = TrialRequest::new(
            self.local,
            addr,
            peer.is_random(),
            u32::from_le_bytes([aa0, aa1, aa2, aa3]),
            u32::from_le_bytes([crc0, crc1, crc2, 0]),
        )
        .map_err(|_| CentralRequestError::Peer)?;
        request
            .validate()
            .map_err(|_| CentralRequestError::LinkParameters)?;
        *pending = Some(CentralAttempt {
            request,
            peer,
            delay,
            profile,
        });
        Ok(())
    }

    /// Consume the complete input after confirming the radio handoff.
    #[must_use]
    pub fn take(&self) -> Option<CentralAttempt> {
        self.pending.borrow_mut().take()
    }

    /// Whether the product supplied another attempt for the runner to consume.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        self.pending.borrow().is_some()
    }

    /// Drop unconsumed input after maintenance supersedes it or denies handoff.
    pub fn discard(&self) {
        *self.pending.borrow_mut() = None;
    }

    /// Product GATT port owned by this foreground runner.
    #[must_use]
    pub const fn gatt(&self) -> &GattPort {
        &self.gatt
    }
}
