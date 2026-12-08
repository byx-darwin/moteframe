#![cfg(all(feature = "ble-ab-ota", feature = "ble-gatt-dual"))]

use ble_controller::Peer;
use core::{
    cell::Cell,
    num::{NonZeroU16, NonZeroU32},
    sync::atomic::{AtomicU32, Ordering},
};
use fr8029dp_bringup::board_work::{BoardWork, WorkWindow};
use fr8029dp_bringup::local_maintenance::{Abort, AbortStatus, Control, Phase, Role};
use fr8029dp_bringup::local_maintenance::{CentralOutcome, CentralRequestError, CentralRequests};
use moteframe_ota::MaintenanceStatus;

const LOCAL: [u8; 6] = [0xe5, 0xd4, 0xc3, 0xb2, 0xa1, 0xd5];
const PEER: Peer = Peer::new([0x7d, 1, 2, 3, 4, 0xc3], true);
const DELAY: NonZeroU16 = NonZeroU16::new(47).unwrap();
const SEED: [u8; 7] = [0x70, 0x83, 0x32, 0x9a, 0x9a, 0x78, 0x56];

#[test]
fn board_work_and_local_control_share_one_maintenance_action() {
    #[derive(Default)]
    struct Panel {
        maintenance: bool,
    }

    impl BoardWork for Panel {
        fn step(&mut self, mut window: WorkWindow<'_>) {
            window.run(NonZeroU32::new(20).unwrap(), || self.maintenance = true);
        }

        fn check_trial(&mut self) -> bool {
            true
        }

        fn local_control(&mut self, control: Control<'_>) {
            if core::mem::take(&mut self.maintenance) {
                control.request(Role::Maintenance);
            }
        }
    }

    let desired = AtomicU32::new(1);
    let phase = AtomicU32::new(1);
    let outcome = AtomicU32::new(1);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let control = || {
        Control::new(
            &desired,
            &phase,
            &denied,
            &abort,
            &central,
            &outcome,
            MaintenanceStatus::Idle,
        )
    };

    let mut panel = Panel::default();
    panel.step(WorkWindow::new(&|| 19));
    panel.local_control(control());
    assert_eq!(control().status().requested, Some(Role::Central));
    panel.step(WorkWindow::new(&|| 20));
    panel.local_control(control());
    assert_eq!(control().status().requested, Some(Role::Maintenance));
    control().request(Role::Central);
    panel.local_control(control());
    assert_eq!(control().status().requested, Some(Role::Central));
}

#[test]
fn requesting_a_role_does_not_report_the_role_as_active() {
    let desired = AtomicU32::new(1);
    let phase = AtomicU32::new(1);
    let outcome = AtomicU32::new(1);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let control = || {
        Control::new(
            &desired,
            &phase,
            &denied,
            &abort,
            &central,
            &outcome,
            MaintenanceStatus::Idle,
        )
    };

    control().request(Role::Maintenance);
    assert_eq!(control().status().phase, Phase::Central);
    assert_eq!(control().status().requested, Some(Role::Maintenance));
    phase.store(3, Ordering::Release);
    assert_eq!(control().status().phase, Phase::ReleasingCentral);
    phase.store(2, Ordering::Release);
    assert_eq!(control().status().phase, Phase::Maintenance);

    control().request(Role::Central);
    phase.store(4, Ordering::Release);
    assert_eq!(control().status().phase, Phase::ReleasingMaintenance);
    desired.store(2, Ordering::Release);
    denied.fetch_add(1, Ordering::Release);
    phase.store(2, Ordering::Release);
    let observed = control().status();
    assert_eq!(observed.requested, Some(Role::Maintenance));
    assert_eq!(observed.phase, Phase::Maintenance);
    assert_eq!(observed.handoff_denials, 1);
}

#[test]
fn local_abort_is_one_shot_and_the_previous_result_clears_when_requeued() {
    let role = AtomicU32::new(2);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let outcome = AtomicU32::new(0);
    let control = Control::new(
        &role,
        &role,
        &denied,
        &abort,
        &central,
        &outcome,
        MaintenanceStatus::Receiving,
    );
    let attempts = Cell::new(0);
    let do_abort = |should_abort| {
        attempts.set(attempts.get() + 1);
        should_abort
    };

    assert_eq!(control.status().abort, AbortStatus::None);
    assert_eq!(control.status().upload, MaintenanceStatus::Receiving);
    assert!(control.request_abort().is_ok());
    assert_eq!(control.status().abort, AbortStatus::Requested);
    assert!(control.request_abort().is_err());
    abort.service(|| do_abort(false));
    assert_eq!(control.status().abort, AbortStatus::Ignored);
    abort.service(|| do_abort(true));
    assert_eq!(attempts.get(), 1);

    assert!(control.request_abort().is_ok());
    assert_eq!(control.status().abort, AbortStatus::Requested);
    abort.service(|| do_abort(true));
    assert_eq!(control.status().abort, AbortStatus::Applied);
    assert_eq!(attempts.get(), 2);
}

#[test]
fn rejects_bad_peer_and_access_address_before_requesting_a_role_change() {
    let role = AtomicU32::new(2);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let outcome = AtomicU32::new(0);
    let control = Control::new(
        &role,
        &role,
        &denied,
        &abort,
        &central,
        &outcome,
        MaintenanceStatus::Idle,
    );
    assert_eq!(
        control.request_central(Peer::new(LOCAL, true), DELAY, SEED),
        Err(CentralRequestError::Peer)
    );
    let address = [1, 2, 3, 4, 5, 0x9a];
    assert_eq!(
        control.request_central(Peer::new(address, true), DELAY, SEED),
        Err(CentralRequestError::Peer)
    );
    assert_eq!(
        control.request_central(PEER, DELAY, [0; 7]),
        Err(CentralRequestError::LinkParameters)
    );
    assert_eq!(control.status().requested, Some(Role::Maintenance));
    assert!(central.take().is_none());
    let public = Peer::new(address, false);
    control.request_central(public, DELAY, SEED).unwrap();
    assert_eq!(central.take().unwrap().into_parts().1, public);
}

#[test]
fn central_request_is_consumed_once_and_abandoning_maintenance_discards_its_input() {
    let desired = AtomicU32::new(2);
    let phase = AtomicU32::new(2);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let outcome = AtomicU32::new(0);
    let control = Control::new(
        &desired,
        &phase,
        &denied,
        &abort,
        &central,
        &outcome,
        MaintenanceStatus::Idle,
    );
    control.request_central(PEER, DELAY, SEED).unwrap();
    assert_eq!(control.status().requested, Some(Role::Central));
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Queued)
    );
    let (request, peer, delay) = central.take().unwrap().into_parts();
    assert_eq!(peer, PEER);
    assert_eq!(delay, DELAY);
    assert_eq!(request.validate(), Ok(()));
    assert!(central.take().is_none());
    phase.store(1, Ordering::Release);
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Busy)
    );
    phase.store(2, Ordering::Release);
    control.request_central(PEER, DELAY, SEED).unwrap();
    control.request(Role::Maintenance);
    assert!(central.take().is_none());
    assert_eq!(control.status().requested, Some(Role::Maintenance));
}

#[test]
fn completed_central_can_queue_a_fresh_attempt_and_maintenance_takes_priority() {
    let desired = AtomicU32::new(1);
    let phase = AtomicU32::new(1);
    let outcome = AtomicU32::new(1);
    let denied = AtomicU32::new(0);
    let abort = Abort::new();
    let central = CentralRequests::new(LOCAL);
    let control = Control::new(
        &desired,
        &phase,
        &denied,
        &abort,
        &central,
        &outcome,
        MaintenanceStatus::Idle,
    );
    assert_eq!(control.status().central, CentralOutcome::Running);
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Busy)
    );
    assert!(!central.has_pending());
    outcome.store(33, Ordering::Release);
    assert_eq!(control.status().central, CentralOutcome::Failed(33));
    assert_eq!(control.request_central(PEER, DELAY, SEED), Ok(()));
    assert!(central.has_pending());
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Queued)
    );
    phase.store(3, Ordering::Release);
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Busy)
    );
    control.request(Role::Maintenance);
    assert!(!central.has_pending());
    phase.store(1, Ordering::Release);
    outcome.store(6, Ordering::Release);
    assert_eq!(control.status().central, CentralOutcome::Succeeded);
    assert_eq!(
        control.request_central(PEER, DELAY, SEED),
        Err(CentralRequestError::Busy)
    );
    assert_eq!(control.status().requested, Some(Role::Maintenance));
    assert!(!central.has_pending());
}
