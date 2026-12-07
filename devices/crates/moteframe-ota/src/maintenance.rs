//! In-session OTA observations for firmware that can also leave maintenance.

use core::task::Poll;

use crate::Error;

/// Work observed by the receiver since construction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenanceStatus {
    /// No in-memory download or outstanding receiver step. Flash and ATT may
    /// still require independent reconciliation before a role transition.
    Idle,
    /// A download can accept the next DATA frame.
    Receiving,
    /// The download awaits a compatible BEGIN or RESUME after a disconnect.
    Suspended,
    /// The last call yielded while handling a frame. Finish polling that frame
    /// or explicitly suspend the connection before switching roles.
    WorkPending,
    /// A published installation was observed. Complete and drain the OTA
    /// response, then follow the board's reboot or recovery policy.
    InstallPending,
    /// A storage operation failed, so the board must reconcile its medium and
    /// durable install record before deciding how to proceed.
    MediaUncertain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Work {
    Idle,
    Pending,
    Installed,
    MediaUncertain,
}

impl Work {
    pub(super) const fn status(self, transfer_suspended: Option<bool>) -> MaintenanceStatus {
        match self {
            Self::Idle => match transfer_suspended {
                None => MaintenanceStatus::Idle,
                Some(false) => MaintenanceStatus::Receiving,
                Some(true) => MaintenanceStatus::Suspended,
            },
            Self::Pending => MaintenanceStatus::WorkPending,
            Self::Installed => MaintenanceStatus::InstallPending,
            Self::MediaUncertain => MaintenanceStatus::MediaUncertain,
        }
    }

    pub(super) const fn cancel_step(&mut self) {
        if matches!(*self, Self::Pending) {
            *self = Self::Idle;
        }
    }

    pub(super) fn observe(&mut self, frame: &[u8], result: Poll<Result<(), Error>>) {
        *self = match (*self, result) {
            (Self::MediaUncertain, _) | (_, Poll::Ready(Err(Error::Media))) => Self::MediaUncertain,
            (Self::Installed, _) | (_, Poll::Ready(Err(Error::Pending))) => Self::Installed,
            (_, Poll::Ready(Ok(()))) if frame == [3] => Self::Installed,
            (_, Poll::Pending) => Self::Pending,
            (_, Poll::Ready(_)) => Self::Idle,
        };
    }
}
