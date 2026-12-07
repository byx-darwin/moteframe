//! Foreground handoff policy for a single-link BLE OTA maintenance session.
//!
//! The product routes its local maintenance entry to this state machine. It
//! stops the old Host application when instructed, keeps the Host runner alive
//! to finish teardown, and starts a new application only in a running phase.

use crate::boot_policy::{BootAction, BootState, Slot};
#[cfg(feature = "ble-ota-role-switch")]
use ble_controller::{HciController, HciError, LinkBackend};
use moteframe_ota::MaintenanceStatus;
#[cfg(feature = "ble-ab-maintenance")]
use {
    crate::gatt_runner::OtaReply,
    ble_host_trouble::{HostPacketPool, host::prelude::Connection},
    core::task::{Context, Poll, Waker},
};

#[cfg(feature = "ble-ab-maintenance")]
pub mod ab;
#[cfg(feature = "ble-dual-role-runner")]
pub mod echo;
#[cfg(feature = "ble-dual-role-runner")]
pub mod runner;

#[cfg(feature = "ble-ab-maintenance")]
/// Product-owned authorization, transfer and boot journal checks.
pub trait MaintenanceOta {
    /// Advance a write using the live Host connection for authorization.
    /// When the connection ends, a missing request signals OTA suspension.
    /// A pending write must wake the foreground when it can make progress.
    fn poll_request(
        &self,
        request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>,
    ) -> Poll<OtaReply>;

    /// Request disconnect after the current ATT response has been acknowledged.
    fn disconnect_after_reply(&self) -> bool {
        false
    }

    /// Finish pending authorization while the controller is idle. The next
    /// advertisement is scheduled only after this call returns.
    fn radio_idle(&self) {}

    /// Observe the live receiver and a fresh, verified A/B journal readback.
    /// A pending observation must wake the runner on state change. A ready
    /// refusal is checked again at the next foreground wake.
    fn poll_exit_check(&self, cx: &mut Context<'_>) -> Poll<ExitCheck>;
}

#[cfg(feature = "ble-ota-role-switch")]
/// Which foreground role may admit new work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The normal Central application can scan or connect.
    Central,
    /// Stop the Central application and let the Host process its teardown.
    StoppingCentral,
    /// The Peripheral application can advertise and handle authorized OTA.
    Maintenance,
    /// Stop admission of new OTA requests and let the Host tear down Peripheral.
    StoppingMaintenance,
    /// Withdrawal of an exit request. Finish radio teardown before restarting Peripheral.
    RestartingMaintenance,
}

/// A fresh board check of NOR availability and the A/B boot journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallState {
    /// NOR is usable and the boot journal has no unconfirmed installation.
    Idle,
    /// A trial image was published or is awaiting confirmation.
    TrialPending,
    /// The board cannot establish the journal or NOR state.
    Uncertain,
}

impl InstallState {
    /// Classify a verified journal readback and an idle NOR. A failed journal
    /// read or an unapplied protection/idle check is represented by None or false.
    #[must_use]
    pub const fn from_readback(state: Option<BootState>, running: Slot, nor_ready: bool) -> Self {
        match (state, nor_ready) {
            (Some(state), true) => match state.boot_action() {
                BootAction::PersistAttempt { .. } => Self::TrialPending,
                BootAction::BootConfirmed(image) if image.slot() as u8 == running as u8 => {
                    Self::Idle
                }
                BootAction::BootConfirmed(_) => Self::Uncertain,
            },
            _ => Self::Uncertain,
        }
    }
}

/// Observations from the OTA receiver and board in the same foreground turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitCheck {
    /// Session-local status from the OTA receiver.
    pub receiver: MaintenanceStatus,
    /// Independent board check. A newly created receiver cannot prove this.
    pub install: InstallState,
    /// The existing GATT request or its ATT response still owns the link.
    pub att_reply_pending: bool,
}

#[cfg(feature = "ble-ota-role-switch")]
/// Reason the device cannot leave its maintenance role yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitError {
    /// Completing the role transition requires a fresh check.
    CheckRequired,
    /// Finish or explicitly abort the transferable data before leaving.
    TransferActive,
    /// The outgoing ATT response has not finished.
    AttReplyPending,
    /// An installed trial requires reboot or confirmation.
    InstallPending,
    /// The NOR or boot journal needs recovery or readback.
    StorageUncertain,
}

#[cfg(feature = "ble-ota-role-switch")]
impl ExitCheck {
    fn permit(self) -> Result<(), ExitError> {
        if self.install == InstallState::Uncertain
            || self.receiver == MaintenanceStatus::MediaUncertain
        {
            return Err(ExitError::StorageUncertain);
        }
        if self.install == InstallState::TrialPending
            || self.receiver == MaintenanceStatus::InstallPending
        {
            return Err(ExitError::InstallPending);
        }
        if self.att_reply_pending {
            return Err(ExitError::AttReplyPending);
        }
        match self.receiver {
            MaintenanceStatus::Idle => Ok(()),
            _ => Err(ExitError::TransferActive),
        }
    }
}

#[cfg(feature = "ble-ota-role-switch")]
/// Error returned while checking the controller and OTA exit together.
#[derive(Debug)]
pub enum HandoffError<E> {
    /// The controller could not establish whether the old role is quiet.
    Radio(HciError<E>),
    /// Leaving OTA requires a fresh successful observation.
    Ota(ExitError),
}

#[cfg(feature = "ble-ota-role-switch")]
/// Single-link role policy. Keep one owner across radio activity and OTA polling.
#[derive(Debug)]
pub struct RoleSwitch {
    phase: Phase,
}

#[cfg(feature = "ble-ota-role-switch")]
impl RoleSwitch {
    /// Start in the normal role after boot and product checks.
    #[must_use]
    pub const fn central() -> Self {
        Self {
            phase: Phase::Central,
        }
    }

    /// Start in maintenance, for example after a local recovery request.
    #[must_use]
    pub const fn maintenance() -> Self {
        Self {
            phase: Phase::Maintenance,
        }
    }

    /// Current phase. During either stopping phase, admit no new role work.
    #[must_use]
    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Enter maintenance, or withdraw an outstanding request to leave it.
    pub const fn request_maintenance(&mut self) {
        self.phase = match self.phase {
            Phase::Central => Phase::StoppingCentral,
            Phase::StoppingMaintenance => Phase::RestartingMaintenance,
            phase => phase,
        };
    }

    /// Begin stopping the OTA Peripheral only after successful exit checks.
    ///
    /// # Errors
    /// Rejects pending ATT or OTA work, a published installation, or unknown storage.
    pub fn request_central(&mut self, exit: ExitCheck) -> Result<Phase, ExitError> {
        if self.phase == Phase::Maintenance {
            exit.permit()?;
            self.phase = Phase::StoppingMaintenance;
        }
        Ok(self.phase)
    }

    /// Try one handoff step using the actual controller's quiet observation.
    ///
    /// Set the application flag only after the old role has stopped issuing
    /// work. Continue polling the Host runner so it can process teardown.
    /// A stopping phase retains ownership until the radio and old HCI events
    /// are clear. Provide a fresh exit check when leaving maintenance.
    ///
    /// # Errors
    /// Returns a controller fault or rejects exit if a check is missing or failed.
    pub fn poll_radio<B: LinkBackend>(
        &mut self,
        controller: &HciController<B>,
        old_application_stopped: bool,
        exit: Option<ExitCheck>,
    ) -> Result<Phase, HandoffError<B::Error>> {
        if old_application_stopped
            && matches!(
                self.phase,
                Phase::StoppingCentral | Phase::StoppingMaintenance | Phase::RestartingMaintenance
            )
        {
            let quiet = controller.radio_quiet().map_err(HandoffError::Radio)?;
            self.advance(quiet, exit).map_err(HandoffError::Ota)
        } else {
            Ok(self.phase)
        }
    }

    fn advance(&mut self, radio_quiet: bool, exit: Option<ExitCheck>) -> Result<Phase, ExitError> {
        if radio_quiet {
            self.phase = match self.phase {
                Phase::StoppingCentral | Phase::RestartingMaintenance => Phase::Maintenance,
                Phase::StoppingMaintenance => {
                    exit.ok_or(ExitError::CheckRequired)?.permit()?;
                    Phase::Central
                }
                phase => phase,
            };
        }
        Ok(self.phase)
    }
}
