//! Board authorization and radio timing shared by the A/B OTA profiles.

use crate::gatt_board_wake as wake;
use ble_host_trouble::{HostPacketPool, host::prelude::Connection};
#[cfg(feature = "ble-signed-release")]
use core::cell::RefCell;
#[cfg(feature = "ble-peripheral-signed")]
use core::sync::atomic::{AtomicU32, Ordering};
use core::{
    cell::Cell,
    task::{Context, Poll},
};
use fr8029d_bringup::{
    boot_policy::Slot,
    ota_roles::ab::MaintenancePolicy,
    wake::{OtaWindowAction, RadioDeadline, next_delay_us, ota_window_action},
};
#[cfg(feature = "ble-signed-release")]
use fr8029d_bringup::{ota_ab_flash::SlotFlash, ota_roles::ab::AbMaintenance};
#[cfg(feature = "ble-signed-release")]
use p256::ecdsa::VerifyingKey;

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

#[cfg(feature = "ble-signed-release")]
pub(super) fn release_key() -> Result<VerifyingKey, p256::ecdsa::Error> {
    VerifyingKey::from_sec1_bytes(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/release-key.sec1"
    )))
}

#[cfg(feature = "ble-signed-release")]
pub(super) fn signed_receiver<'a, P: MaintenancePolicy>(
    flash: &'a RefCell<SlotFlash>,
    running: Slot,
    key: &'a VerifyingKey,
    policy: &'a P,
) -> AbMaintenance<'a, SlotFlash, P> {
    AbMaintenance::new_signed(
        flash,
        running,
        *include_bytes!(concat!(env!("OUT_DIR"), "/release-class.bin")),
        if cfg!(feature = "ble-gatt-freertos") {
            moteframe_ota::release::Runtime::FreeRtos
        } else {
            moteframe_ota::release::Runtime::BareMetal
        },
        u32::from_le_bytes(*include_bytes!(concat!(
            env!("OUT_DIR"),
            "/release-sequence.bin"
        ))),
        key,
        policy,
    )
}

// SWD bench authorization for Peripheral-only images. Set to 1 to enable
// writes and back to 0 to revoke. Each reset starts disarmed.
#[cfg(feature = "ble-peripheral-signed")]
#[unsafe(no_mangle)]
static FR29_OTA_ARM: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "ble-peripheral-signed")]
pub(super) async fn run_peripheral<B: ble_controller::LinkBackend<Error = u32>>(
    backend: B,
    resources: &mut fr8029d_bringup::gatt_runner::Resources,
    identity: fr8029d_bringup::gatt_runner::GattIdentity,
    report: impl FnMut(fr8029d_bringup::gatt_runner::GattReport),
) -> fr8029d_bringup::gatt_runner::GattRunError<u32> {
    use ble_controller::{Controller, HciController};
    use fr8029d_bringup::gatt_runner::{GattRunError, run_peripheral_maintenance};

    let Ok(key) = release_key() else {
        return GattRunError::Profile;
    };
    let running = active_slot();
    // SAFETY: Startup checked VTOR. This foreground is the sole QSPI writer
    // and the maintenance policy gates operations on the radio deadline.
    let flash = RefCell::new(unsafe { SlotFlash::new(running) });
    let policy = BenchPolicy::new(|| FR29_OTA_ARM.load(Ordering::Acquire) == 1);
    let ota = signed_receiver(&flash, running, &key, &policy);
    let hci = HciController::new_with_external_wake(Controller::new(backend, identity.version));
    run_peripheral_maintenance(&hci, resources, identity, report, &ota).await
}
