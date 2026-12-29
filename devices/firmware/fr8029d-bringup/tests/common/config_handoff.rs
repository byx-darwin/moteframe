//! Host composition only. A single NOR backs the two real storage formats.
use super::{Nor, Receiver, Slot, frame, image, load, manifest, send};
use fr8029d_bringup::{
    flash_layout::{CONFIG_A, CONFIG_B},
    ota_roles::{ExitCheck, ExitError, InstallState, Phase, RoleSwitch},
};
use moteframe_storage::{
    deferred::{DeferredConfig, SaveState, SaveWindow},
    snapshot::ConfigStore,
};
use std::num::NonZeroU32;

#[path = "quiet_radio.rs"]
mod quiet_radio;
use quiet_radio::controller;

#[path = "config_slots.rs"]
mod config_slots;
use config_slots::{CancelledDownload, DOWNLOAD_BYTES, Slots};

fn check_config(nor: &mut Nor, value: u8) {
    let mut slots = Slots { nor, request: None };
    let mut store = ConfigStore::<_, 256>::open(&mut slots, 512, 1..=1).unwrap();
    let mut readback = [0; 300];
    assert_eq!(store.load(&mut readback), Ok(Some((1, 300))));
    assert_eq!(readback, [value; 300]);
}

#[test]
fn sequential_config_and_ota_handoff_preserves_both_partitions() {
    let hci = controller();
    hci.command(0x0c03, &[]).unwrap();
    let mut roles = RoleSwitch::central();
    let mut nor = Nor::new(Slot::A, Slot::B, &image(Slot::A, 0x32, 5120));
    let config = CONFIG_A.start as usize..CONFIG_B.end as usize;
    nor.bytes[config.clone()].fill(0xff);
    let before = nor.bytes.clone();
    let writes = nor.writes;
    let erases = nor.erases.len();
    {
        let mut request = || {
            roles.request_maintenance();
            assert_eq!(
                roles.poll_radio(&hci, false, None).unwrap(),
                Phase::StoppingCentral
            );
        };
        let mut slots = Slots {
            nor: &mut nor,
            request: Some(&mut request),
        };
        let store = ConfigStore::<_, 256>::open(&mut slots, 512, 1..=1).unwrap();
        let mut save = DeferredConfig::new(1, [6; 300], NonZeroU32::new(100).unwrap(), store);
        assert_eq!(save.flush(SaveWindow::Acquiring), Ok(SaveState::Pending));
        save.apply(1, [8; 300]);
        assert_eq!(
            save.flush(SaveWindow::Reserved { available_us: 99 }),
            Ok(SaveState::Pending)
        );
        assert_eq!(
            save.flush(SaveWindow::Reserved { available_us: 100 }),
            Ok(SaveState::Saved)
        );
    }
    assert_eq!(
        roles.phase(),
        Phase::StoppingCentral,
        "request not injected"
    );
    assert_eq!(nor.writes - writes, 3);
    assert_eq!(nor.erases.len() - erases, 1);
    assert!(nor.bytes[..config.start] == before[..config.start]);
    assert!(nor.bytes[config.end..] == before[config.end..]);
    check_config(&mut nor, 8);
    assert_eq!(
        roles.poll_radio(&hci, true, None).unwrap(),
        Phase::Maintenance
    );

    let candidate = image(Slot::B, 0x57, 5143);
    let expected = CancelledDownload::before(&nor, &candidate);
    let trusted = manifest(&candidate).unwrap();
    let record = load(&mut &mut nor).unwrap().unwrap();
    let mut exit;
    {
        let mut rx = Receiver::new_ab(&mut nor, Slot::A, trusted);
        rx.receive(&frame(1, &trusted, None)).unwrap();
        send(&mut rx, 0, &candidate[..DOWNLOAD_BYTES]).unwrap();
        rx.suspend();
        exit = ExitCheck {
            receiver: rx.maintenance_status(),
            install: InstallState::Uncertain,
            att_reply_pending: false,
        };
        assert_eq!(exit.receiver, moteframe_ota::MaintenanceStatus::Suspended);
        assert_eq!(
            roles.request_central(exit),
            Err(ExitError::StorageUncertain)
        );
        exit.install = InstallState::from_readback(Some(record.state), Slot::A, true);
        assert_eq!(roles.request_central(exit), Err(ExitError::TransferActive));
        rx.abort();
        exit.receiver = rx.maintenance_status();
        assert_eq!(exit.receiver, moteframe_ota::MaintenanceStatus::Idle);
    }
    let reopened = load(&mut &mut nor).unwrap().unwrap();
    assert_eq!(reopened, record);
    exit.install = InstallState::from_readback(Some(reopened.state), Slot::A, true);
    assert_eq!(roles.request_central(exit), Ok(Phase::StoppingMaintenance));
    let final_record = load(&mut &mut nor).unwrap().unwrap();
    assert_eq!(final_record, record);
    exit.install = InstallState::from_readback(Some(final_record.state), Slot::A, true);
    assert_eq!(
        roles.poll_radio(&hci, true, Some(exit)).unwrap(),
        Phase::Central
    );

    expected.check(&nor);
    check_config(&mut nor, 8);
}
