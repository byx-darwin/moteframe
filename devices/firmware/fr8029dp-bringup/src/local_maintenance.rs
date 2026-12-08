//! Local product controls for the FR8029DP OTA runner.

use core::sync::atomic::{AtomicU32, Ordering};
use moteframe_ota::MaintenanceStatus;

#[cfg(feature = "ble-gatt-dual")]
use {ble_controller::Peer, core::num::NonZeroU16};

#[cfg(feature = "ble-gatt-dual")]
mod central_requests;
#[cfg(feature = "ble-gatt-dual")]
pub use central_requests::{CentralAttempt, CentralRequestError, CentralRequests};
#[cfg(feature = "ble-gatt-dual")]
mod gatt_port;
#[cfg(feature = "ble-gatt-dual")]
pub use gatt_port::{
    CentralGatt, GattPort, GattSession, GattState, GattValue, GattWriteError, GattWriteOutcome,
};

/// Requested role of the single BLE Host and radio.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Resume the product's normal Central activity.
    Central = 1,
    /// Provide the OTA service as Peripheral.
    Maintenance = 2,
}

/// Observed phase of the BLE runner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The role loop has yet to start or has already exited.
    Inactive,
    /// Central owns the role slot.
    Central,
    /// The OTA Peripheral owns the role slot.
    Maintenance,
    /// The runner is retiring the Central role.
    ReleasingCentral,
    /// The runner is retiring the Peripheral role.
    ReleasingMaintenance,
    /// The observed raw phase is outside the supported values.
    Unknown,
}

/// Outcome of the most recent Central attempt.
#[cfg(feature = "ble-gatt-dual")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralOutcome {
    /// No Central attempt has started in this runner.
    Idle,
    /// Scanning, connecting, exchanging GATT data or waiting for disconnect.
    Running,
    /// The GATT exchange and disconnect both completed.
    Succeeded,
    /// The runner stopped the attempt for a requested role change.
    Interrupted,
    /// The attempt ended with the reported stage code.
    Failed(u32),
}

#[cfg(feature = "ble-gatt-dual")]
impl CentralOutcome {
    fn read(result: &AtomicU32) -> Self {
        match result.load(Ordering::Acquire) {
            0 => Self::Idle,
            1 => Self::Running,
            6 => Self::Succeeded,
            27 => Self::Interrupted,
            code => Self::Failed(code),
        }
    }
}

/// Result of the local one-shot request to abandon an upload.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AbortStatus {
    /// The runner has received no request in this session.
    None = 0,
    /// A verified offer or suspended upload was abandoned.
    Applied = 1,
    /// The request was consumed while cancellation was inapplicable.
    Ignored = 2,
    /// The foreground runner has yet to service the request.
    Requested = 3,
}

/// A cancellation request already awaits the foreground runner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AbortAlreadyRequested;

/// One-shot mailbox. The BLE foreground is the single consumer.
#[repr(transparent)]
#[derive(Debug, Default)]
pub struct Abort(AtomicU32);

impl Abort {
    /// Start with no pending request.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicU32::new(AbortStatus::None as u32))
    }

    /// Clear previous observations before starting a new OTA runner.
    pub fn reset(&self) {
        self.0.store(AbortStatus::None as u32, Ordering::Release);
    }

    /// Publish a one-shot request with a fresh status.
    /// # Errors
    /// Returns an error when a previous request is still outstanding.
    pub fn request(&self) -> Result<(), AbortAlreadyRequested> {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state != AbortStatus::Requested as u32).then_some(AbortStatus::Requested as u32)
            })
            .map(|_| ())
            .map_err(|_| AbortAlreadyRequested)
    }

    /// Apply a pending request once, using the runner's live safety checks.
    /// Call only from the foreground consumer.
    pub fn service(&self, abort_suspended: impl FnOnce() -> bool) {
        if self.status() == AbortStatus::Requested {
            let result = if abort_suspended() {
                AbortStatus::Applied
            } else {
                AbortStatus::Ignored
            };
            self.0.store(result as u32, Ordering::Release);
        }
    }

    /// Observe the latest request or its result.
    #[must_use]
    pub fn status(&self) -> AbortStatus {
        match self.0.load(Ordering::Acquire) {
            1 => AbortStatus::Applied,
            2 => AbortStatus::Ignored,
            3 => AbortStatus::Requested,
            _ => AbortStatus::None,
        }
    }
}

/// Product-facing observations sampled by the foreground callback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    /// Role requested by the product or the qualification harness.
    pub requested: Option<Role>,
    /// Role actually reported by the runner.
    pub phase: Phase,
    /// Most recent Central attempt result.
    #[cfg(feature = "ble-gatt-dual")]
    pub central: CentralOutcome,
    /// OTA work observed at the start of this callback.
    pub upload: MaintenanceStatus,
    /// Number of durable handoffs refused since the runner started.
    pub handoff_denials: u32,
    /// Status of the most recent local cancellation request.
    pub abort: AbortStatus,
}

/// Borrowed foreground control, with no ownership of the radio or NOR.
#[derive(Debug)]
pub struct Control<'a> {
    requested: &'a AtomicU32,
    phase: &'a AtomicU32,
    denied: &'a AtomicU32,
    abort: &'a Abort,
    #[cfg(feature = "ble-gatt-dual")]
    central: &'a CentralRequests,
    #[cfg(feature = "ble-gatt-dual")]
    central_result: &'a AtomicU32,
    upload: MaintenanceStatus,
}

impl<'a> Control<'a> {
    /// Bind the runner's requests, observations and sampled OTA work.
    #[must_use]
    pub const fn new(
        requested: &'a AtomicU32,
        phase: &'a AtomicU32,
        denied: &'a AtomicU32,
        abort: &'a Abort,
        #[cfg(feature = "ble-gatt-dual")] central: &'a CentralRequests,
        #[cfg(feature = "ble-gatt-dual")] central_result: &'a AtomicU32,
        upload: MaintenanceStatus,
    ) -> Self {
        Self {
            requested,
            phase,
            denied,
            abort,
            #[cfg(feature = "ble-gatt-dual")]
            central,
            #[cfg(feature = "ble-gatt-dual")]
            central_result,
            upload,
        }
    }

    /// Request a role. Dual-role products use `request_central` to submit the
    /// selected peer and connection seed together with the role.
    pub fn request(&self, role: Role) {
        #[cfg(feature = "ble-gatt-dual")]
        if role == Role::Maintenance {
            self.central.discard();
        }
        self.requested.store(role as u32, Ordering::Release);
    }

    /// Queue one validated attempt to a public or static-random peer. Supply a
    /// fresh seven-byte seed from the product's entropy source. A finished
    /// Central attempt can be retried after the former Host and radio work drains.
    /// # Errors
    /// Rejects a live Central role, outstanding request or invalid parameters.
    #[cfg(feature = "ble-gatt-dual")]
    pub fn request_central(
        &self,
        peer: Peer,
        receive_delay_us: NonZeroU16,
        seed: [u8; 7],
    ) -> Result<(), CentralRequestError> {
        self.submit_central(peer, receive_delay_us, seed, None)
    }

    /// Start a product GATT session for the selected peer and characteristic.
    /// # Errors
    /// Applies the same admission conditions as [Self::request_central].
    #[cfg(feature = "ble-gatt-dual")]
    pub fn request_gatt(
        &self,
        peer: Peer,
        receive_delay_us: NonZeroU16,
        seed: [u8; 7],
        profile: CentralGatt,
    ) -> Result<(), CentralRequestError> {
        self.submit_central(peer, receive_delay_us, seed, Some(profile))
    }

    /// Access this runner's product GATT state, writes and notifications.
    #[cfg(feature = "ble-gatt-dual")]
    #[must_use]
    pub fn gatt(&self) -> &GattPort {
        self.central.gatt()
    }

    #[cfg(feature = "ble-gatt-dual")]
    fn submit_central(
        &self,
        peer: Peer,
        receive_delay_us: NonZeroU16,
        seed: [u8; 7],
        profile: Option<CentralGatt>,
    ) -> Result<(), CentralRequestError> {
        match self.phase.load(Ordering::Acquire) {
            3 => return Err(CentralRequestError::Busy),
            1 if self.requested.load(Ordering::Acquire) != Role::Central as u32
                || !matches!(
                    CentralOutcome::read(self.central_result),
                    CentralOutcome::Succeeded | CentralOutcome::Failed(_)
                ) =>
            {
                return Err(CentralRequestError::Busy);
            }
            _ => {}
        }
        self.central.queue(peer, receive_delay_us, seed, profile)?;
        self.request(Role::Central);
        Ok(())
    }

    /// Queue cancellation of an accepted offer or suspended upload after disconnect.
    /// # Errors
    /// Returns an error when a previous request is still outstanding.
    pub fn request_abort(&self) -> Result<(), AbortAlreadyRequested> {
        self.abort.request()
    }

    /// Read current observations. Only the runner makes the handoff decision.
    #[must_use]
    pub fn status(&self) -> Status {
        Status {
            requested: match self.requested.load(Ordering::Acquire) {
                1 => Some(Role::Central),
                2 => Some(Role::Maintenance),
                _ => None,
            },
            phase: match self.phase.load(Ordering::Acquire) {
                0 => Phase::Inactive,
                1 => Phase::Central,
                2 => Phase::Maintenance,
                3 => Phase::ReleasingCentral,
                4 => Phase::ReleasingMaintenance,
                _ => Phase::Unknown,
            },
            #[cfg(feature = "ble-gatt-dual")]
            central: CentralOutcome::read(self.central_result),
            upload: self.upload,
            handoff_denials: self.denied.load(Ordering::Acquire),
            abort: self.abort.status(),
        }
    }
}
