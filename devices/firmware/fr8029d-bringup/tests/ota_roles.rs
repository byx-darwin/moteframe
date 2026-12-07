//! Role transitions must yield to BLE teardown and pending OTA work.
#![cfg(feature = "ble-ota-role-switch")]
#![allow(clippy::unwrap_used, reason = "fixture and HCI setup must fail loudly")]
use ble_controller::{
    Advertisement, Controller, HciController, LinkBackend, LinkEvent, LinkFrame, TxAdmission,
    Version,
};
use fr8029d_bringup::ota_roles::{
    ExitCheck, ExitError, HandoffError, InstallState, Phase, RoleSwitch,
};
use moteframe_ota::MaintenanceStatus;

const SAFE: ExitCheck = ExitCheck {
    receiver: MaintenanceStatus::Idle,
    install: InstallState::Idle,
    att_reply_pending: false,
};

#[derive(Debug)]
struct BenchRadio;

impl LinkBackend for BenchRadio {
    type Error = ();
    fn reset(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn advertise(&mut self, _: &Advertisement) -> Result<(), ()> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), ()> {
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<LinkEvent>, ()> {
        Ok(None)
    }
    fn transmit(&mut self, _: u32, _: LinkFrame) -> Result<TxAdmission, ()> {
        Ok(TxAdmission::Busy)
    }
    fn connection_update(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
    fn channel_map(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}

fn controller() -> HciController<BenchRadio> {
    HciController::new(Controller::new(BenchRadio, Version::new(8, 0xffff, 1)))
}

fn advertise(hci: &HciController<BenchRadio>) {
    hci.command(0x2005, &[1, 2, 3, 4, 5, 0xc0]).unwrap();
    hci.command(0x2006, &[0x20, 0, 0x20, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7, 0])
        .unwrap();
    hci.command(0x200a, &[1]).unwrap();
}

#[test]
fn waits_for_hci_to_drain_in_both_directions() {
    let hci = controller();
    let mut roles = RoleSwitch::central();
    roles.request_maintenance();
    assert_eq!(roles.phase(), Phase::StoppingCentral);
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::StoppingCentral
    );
    hci.command(0x0c03, &[]).unwrap();
    assert_eq!(
        roles.poll_radio(&hci, false, None).unwrap(),
        Phase::StoppingCentral
    );
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::Maintenance
    );

    advertise(&hci);
    assert_eq!(roles.request_central(SAFE), Ok(Phase::StoppingMaintenance));
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::StoppingMaintenance
    );
    hci.command(0x200a, &[0]).unwrap();
    assert!(matches!(
        roles.poll_radio(&hci, true, None),
        Err(HandoffError::Ota(ExitError::CheckRequired))
    ));
    assert_eq!(
        roles.poll_radio(&hci, true, Some(SAFE)).unwrap(),
        Phase::Central
    );
}

#[test]
fn incomplete_download_and_unconfirmed_finish_hold_maintenance() {
    let mut roles = RoleSwitch::maintenance();
    for (receiver, err) in [
        (MaintenanceStatus::Receiving, ExitError::TransferActive),
        (MaintenanceStatus::Suspended, ExitError::TransferActive),
        (MaintenanceStatus::WorkPending, ExitError::TransferActive),
        (MaintenanceStatus::InstallPending, ExitError::InstallPending),
        (
            MaintenanceStatus::MediaUncertain,
            ExitError::StorageUncertain,
        ),
    ] {
        assert_eq!(
            roles.request_central(ExitCheck { receiver, ..SAFE }),
            Err(err)
        );
        assert_eq!(roles.phase(), Phase::Maintenance);
    }
    assert_eq!(
        roles.request_central(ExitCheck {
            att_reply_pending: true,
            ..SAFE
        }),
        Err(ExitError::AttReplyPending)
    );
    assert_eq!(roles.phase(), Phase::Maintenance);
}

#[test]
fn publication_after_exit_request_cannot_start_a_central_session() {
    let hci = controller();
    hci.command(0x0c03, &[]).unwrap();
    let mut roles = RoleSwitch::maintenance();
    assert_eq!(roles.request_central(SAFE), Ok(Phase::StoppingMaintenance));
    for (install, err) in [
        (InstallState::TrialPending, ExitError::InstallPending),
        (InstallState::Uncertain, ExitError::StorageUncertain),
    ] {
        let actual = roles.poll_radio(&hci, true, Some(ExitCheck { install, ..SAFE }));
        assert!(matches!(actual, Err(HandoffError::Ota(e)) if e == err));
        assert_eq!(roles.phase(), Phase::StoppingMaintenance);
    }
    advertise(&hci);
    roles.request_maintenance();
    assert_eq!(roles.phase(), Phase::RestartingMaintenance);
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::RestartingMaintenance
    );
    hci.command(0x200a, &[0]).unwrap();
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::Maintenance
    );
}
