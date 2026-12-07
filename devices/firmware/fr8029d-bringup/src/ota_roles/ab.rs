//! Connect the shared GATT maintenance path to the slot-bound OTA receiver.

use super::{ExitCheck, InstallState, MaintenanceOta};
use crate::{
    boot_journal,
    boot_policy::Slot,
    gatt_runner::OtaReply,
    ota::{AbInstall, Error, Medium, Receiver},
};
use ble_host_trouble::{HostPacketPool, host::prelude::Connection};
use core::{
    cell::RefCell,
    fmt,
    task::{Context, Poll, Waker},
};
use moteframe_ota::MaintenanceStatus;
// Include the NOR status reads in the existing 5 ms journal read budget.
const EXIT_CHECK_US: u32 = 6_000;

/// The inactive image and boot journal serviced by the same NOR owner.
pub trait AbMedium: Medium + boot_journal::Medium {
    /// Verify the controller and NOR are idle and the normal protection is set.
    ///
    /// # Errors
    /// A busy, unprotected or unreadable medium cannot authorize leaving OTA.
    fn check_idle_protection(&mut self) -> Result<(), Error>;
}

/// Product authorization and radio timing for the maintenance application.
pub trait MaintenancePolicy {
    /// Check the live connection's authorization for the current request.
    /// Called for each step of a write, including a replayed FINISH.
    fn may_write(&self, connection: &Connection<'_, HostPacketPool>, frame: &[u8]) -> bool;

    /// Reserve a window in which one synchronous Flash step can complete.
    /// Return ready true to allow the step, pending to wait and register a
    /// wake, or ready false when the current write must retry after reconnect.
    /// Check the current deadline again for every invocation.
    fn poll_flash_window(&self, budget_us: u32, cx: &mut Context<'_>) -> Poll<bool>;
}

/// A foreground A/B receiver retained across maintenance connections.
///
/// Transfer state, journal reads and protection checks use the same owner.
/// Only the foreground may operate this storage. After constructing the
/// adapter, keep direct storage access outside of an active maintenance run.
pub struct AbMaintenance<'a, M: AbMedium, P> {
    receiver: RefCell<Receiver<SharedMedium<'a, M>, AbInstall>>,
    storage: &'a RefCell<M>,
    running: Slot,
    policy: &'a P,
}

impl<M: AbMedium, P> fmt::Debug for AbMaintenance<'_, M, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbMaintenance")
            .field("running_slot", &self.running)
            .finish_non_exhaustive()
    }
}

impl<'a, M: AbMedium, P> AbMaintenance<'a, M, P> {
    /// Start maintenance with the running slot and preapproved image manifest.
    /// The running slot comes from the linked entry after boot confirmation.
    #[must_use]
    pub const fn new(
        storage: &'a RefCell<M>,
        running: Slot,
        trusted: [u8; 40],
        policy: &'a P,
    ) -> Self {
        Self {
            receiver: RefCell::new(Receiver::new_ab(SharedMedium(storage), running, trusted)),
            storage,
            running,
            policy,
        }
    }

    /// Discard a suspended, unpublished download on explicit local cancellation.
    /// Request Central through the role control to wake its exit checks.
    /// Returns false during active work, after publication or on uncertain media.
    pub fn abort_suspended(&self) -> bool {
        let Ok(mut receiver) = self.receiver.try_borrow_mut() else {
            return false;
        };
        if receiver.maintenance_status() != MaintenanceStatus::Suspended {
            return false;
        }
        receiver.abort();
        true
    }
}

impl<M: AbMedium, P: MaintenancePolicy> MaintenanceOta for AbMaintenance<'_, M, P> {
    fn poll_request(
        &self,
        request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>,
    ) -> Poll<OtaReply> {
        let Ok(mut receiver) = self.receiver.try_borrow_mut() else {
            return Poll::Ready(OtaReply::Retry);
        };
        let Some((connection, request, waker)) = request else {
            receiver.suspend();
            return Poll::Ready(OtaReply::Accepted);
        };
        if !self.policy.may_write(connection, request) {
            receiver.suspend();
            return Poll::Ready(OtaReply::Rejected);
        }
        let mut cx = Context::from_waker(waker);
        let mut denied = None;
        let response = receiver.poll_receive_with_budget(request, |budget| {
            let window = self.policy.poll_flash_window(budget, &mut cx);
            if window == Poll::Ready(true) {
                return true;
            }
            denied = Some(window);
            false
        });
        if denied == Some(Poll::Ready(false)) {
            receiver.suspend();
            return Poll::Ready(OtaReply::Retry);
        }
        if response.is_pending() && denied.is_none() {
            // A bounded step yielded. Continue after the Host services the link.
            waker.wake_by_ref();
        }
        response.map(|result| match result {
            Ok(()) => OtaReply::Accepted,
            Err(_) => OtaReply::Rejected,
        })
    }

    fn poll_exit_check(&self, cx: &mut Context<'_>) -> Poll<ExitCheck> {
        let receiver = self
            .receiver
            .try_borrow()
            .map_or(MaintenanceStatus::WorkPending, |receiver| {
                receiver.maintenance_status()
            });
        let mut exit = ExitCheck {
            receiver,
            install: InstallState::Uncertain,
            // The GATT runner fences the ATT reply before polling the stop.
            att_reply_pending: false,
        };
        if receiver != MaintenanceStatus::Idle {
            return Poll::Ready(exit);
        }
        if !core::task::ready!(self.policy.poll_flash_window(EXIT_CHECK_US, cx)) {
            return Poll::Ready(exit);
        }
        if let Ok(mut storage) = self.storage.try_borrow_mut()
            && storage.check_idle_protection().is_ok()
        {
            let state = boot_journal::load(&mut *storage)
                .ok()
                .flatten()
                .map(|record| record.state);
            exit.install = InstallState::from_readback(state, self.running, true);
        }
        Poll::Ready(exit)
    }
}

// A loan never outlives the synchronous call to the underlying medium.
struct SharedMedium<'a, M>(&'a RefCell<M>);

impl<M: Medium> Medium for SharedMedium<'_, M> {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .read(offset, bytes)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .erase(offset)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .program(offset, bytes)
    }
}

impl<M: boot_journal::Medium> boot_journal::Medium for SharedMedium<'_, M> {
    type Error = Error;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .read(offset, bytes)
            .map_err(|_| Error::Media)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .erase(offset)
            .map_err(|_| Error::Media)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .program(offset, bytes)
            .map_err(|_| Error::Media)
    }
}
