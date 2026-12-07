//! Board authorization and radio timing shared by the A/B OTA profiles.

use crate::gatt_board_wake as wake;
use ble_host_trouble::{HostPacketPool, host::prelude::Connection};
use core::{
    cell::Cell,
    task::{Context, Poll},
};
use fr8029d_bringup::{
    boot_policy::Slot,
    ota_roles::ab::MaintenancePolicy,
    wake::{OtaWindowAction, RadioDeadline, next_delay_us, ota_window_action},
};

pub(super) struct BenchPolicy<F> {
    maintenance_armed: F,
    blocked_since: Cell<Option<u32>>,
}

impl<F> BenchPolicy<F> {
    pub(super) const fn new(maintenance_armed: F) -> Self {
        Self {
            maintenance_armed,
            blocked_since: Cell::new(None),
        }
    }
}

impl<F: Fn() -> bool> MaintenancePolicy for BenchPolicy<F> {
    fn may_write(&self, _: &Connection<'_, HostPacketPool>, _: &[u8]) -> bool {
        // The board must authorize writes through its local SWD mailbox. A recovery
        // advertisement caused by an inconclusive boot read grants no write access.
        (self.maintenance_armed)()
    }

    fn poll_flash_window(&self, budget_us: u32, cx: &mut Context<'_>) -> Poll<bool> {
        let now = wake::snapshot();
        let radio = wake::radio_deadline();
        let fits = now.is_some_and(|now| match radio {
            None => true,
            Some(RadioDeadline::Completion { .. }) => false,
            Some(_) => next_delay_us(now, 0, radio, None).is_some_and(|left| left >= budget_us),
        });
        if fits {
            self.blocked_since.set(None);
            return Poll::Ready(true);
        }
        let mut since = self.blocked_since.get();
        let action = ota_window_action(&mut since, Some((now, radio)));
        self.blocked_since.set(since);
        match action {
            OtaWindowAction::Continue => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            OtaWindowAction::WaitForRadio => Poll::Pending,
            OtaWindowAction::Retry => Poll::Ready(false),
        }
    }
}

pub(super) const fn active_slot() -> Slot {
    if cfg!(feature = "boot-slot-a") {
        Slot::A
    } else {
        Slot::B
    }
}
