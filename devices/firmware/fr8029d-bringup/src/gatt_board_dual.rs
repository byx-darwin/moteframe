//! FR8029D bench entry for the single-link Central and A/B OTA roles.

use super::ota_board::{BenchPolicy, active_slot};
use ble_controller::{Controller, HciController, LinkBackend};
use core::{
    cell::{Cell, RefCell},
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicU32, Ordering},
};
use embassy_time::{Duration, Timer};
#[cfg(not(feature = "ble-dual-role-signed"))]
use fr8029d_bringup::ota_roles::ab::AbMaintenance;
use fr8029d_bringup::{
    gatt_runner::{GattIdentity, GattReport, GattRunError, Resources},
    ota_ab_flash::SlotFlash,
    ota_roles::{
        Phase,
        echo::EchoCentral,
        runner::{RequestedRole, RoleControl, run_dual_role},
    },
};

// The host can receive an ATT write response and two notifications in one slot.
const _: () = assert!(
    ble_host_trouble::host::config::L2CAP_RX_QUEUE_SIZE >= 3,
    "use build-radio.sh --role dual to select the dual-role RX queue"
);

// SWD-only bench mailbox: 1 enters maintenance; 2 exits when the receiver is
// idle; 3 discards a suspended, unpublished transfer before requesting exit.
#[unsafe(no_mangle)]
static FR29_ROLE_REQUEST: AtomicU32 = AtomicU32::new(0);

// SWD-only status: current phase, completed and failed synthetic exchanges.
#[unsafe(no_mangle)]
static FR29_ROLE_STATUS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

pub(super) async fn run<B: LinkBackend<Error = u32>>(
    backend: B,
    resources: &mut Resources,
    identity: GattIdentity,
    report: impl FnMut(GattReport),
) -> GattRunError<u32> {
    let hci = HciController::new_with_external_wake(Controller::new(backend, identity.version));
    let control = RoleControl::new(RequestedRole::Central);
    let requested = Cell::new(RequestedRole::Central);
    let armed = Cell::new(false);
    let policy = BenchPolicy::new(|| armed.get());
    let central = EchoCentral::new();
    let running = active_slot();
    // SAFETY: Startup verified VTOR. This executor exclusively owns QSPI
    // and the SlotFlash adapter only runs it in a reserved radio window.
    let flash = RefCell::new(unsafe { SlotFlash::new(running) });
    #[cfg(not(feature = "ble-dual-role-signed"))]
    let ota = AbMaintenance::new(
        &flash,
        running,
        *include_bytes!(concat!(env!("OUT_DIR"), "/ota-manifest.bin")),
        &policy,
    );
    #[cfg(feature = "ble-dual-role-signed")]
    let Ok(key) = super::ota_board::release_key() else {
        return GattRunError::Profile;
    };
    #[cfg(feature = "ble-dual-role-signed")]
    let ota = super::ota_board::signed_receiver(&flash, running, &key, &policy);
    let mut app = pin!(run_dual_role(
        &hci, resources, identity, &control, &central, &ota, report
    ));
    let mut mailbox = pin!(async {
        loop {
            let role = match FR29_ROLE_REQUEST.swap(0, Ordering::AcqRel) {
                1 => {
                    armed.set(true);
                    Some(RequestedRole::Maintenance)
                }
                2 => Some(RequestedRole::Central),
                3 if ota.abort_suspended() => {
                    armed.set(false);
                    Some(RequestedRole::Central)
                }
                _ => None,
            };
            if let Some(role) = role {
                requested.set(role);
                control.request(role);
            }
            if requested.get() == RequestedRole::Central && control.phase() == Phase::Central {
                armed.set(false);
            }
            FR29_ROLE_STATUS[0].store(
                match control.phase() {
                    Phase::Central => 1,
                    Phase::StoppingCentral => 2,
                    Phase::Maintenance => 3,
                    Phase::StoppingMaintenance => 4,
                    Phase::RestartingMaintenance => 5,
                },
                Ordering::Relaxed,
            );
            FR29_ROLE_STATUS[1].store(central.completed(), Ordering::Relaxed);
            FR29_ROLE_STATUS[2].store(central.failed(), Ordering::Relaxed);
            Timer::after(Duration::from_millis(50)).await;
        }
    });
    poll_fn(|cx| {
        let _ = mailbox.as_mut().poll(cx);
        app.as_mut().poll(cx)
    })
    .await
}
