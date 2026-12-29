//! One foreground session, one simulated NOR, no board or GATT transport.
#![allow(
    clippy::unwrap_used,
    reason = "fail on an invalid fixture or unexpected storage result"
)]

use super::{SESSION, command, count, mic_config, mic_session, mic1, quiet_radio};
use ble_controller::HciController;
use fr8029d_bringup::{
    boot_journal::load,
    boot_policy::Slot,
    flash_layout::{CONFIG_A, CONFIG_B},
    ota::{Error, Receiver, manifest},
    ota_roles::{ExitCheck, ExitError, InstallState, Phase, RoleSwitch},
};
use moteframe_ota::MaintenanceStatus;
use moteframe_storage::{deferred::ConfigMedia, snapshot::ConfigStore};
use std::cell::RefCell;

#[path = "config_slots.rs"]
mod config_slots;
#[allow(
    clippy::mut_mut,
    reason = "journal storage is implemented for a mutable NOR borrow"
)]
#[path = "ota_ab_medium.rs"]
mod medium;
use config_slots::{CancelledDownload, DOWNLOAD_BYTES, Slots};
use medium::{Nor, image};

const SCHEMA: u32 = u32::from_le_bytes(*b"MIC\x01");
thread_local! {
    // Attached only for this case. The other MIC fixtures retain their RAM backend.
    static FLASH: RefCell<Option<Nor>> = const { RefCell::new(None) };
}

fn read_stride(nor: &mut Nor) -> u16 {
    let mut slots = Slots { nor, request: None };
    let mut store = ConfigStore::<_, 256>::open(&mut slots, 2, SCHEMA..=SCHEMA).unwrap();
    let mut raw = [0; 2];
    assert_eq!(store.load(&mut raw), Ok(Some((SCHEMA, 2))));
    u16::from_le_bytes(raw)
}

pub(super) fn restore() -> Option<u16> {
    FLASH.with_borrow_mut(|slot| slot.as_mut().map(read_stride))
}

pub(super) fn commit(stride: u16) {
    FLASH.with_borrow_mut(|slot| {
        let Some(nor) = slot else { return };
        assert!(!mic1::running());
        let mut slots = Slots { nor, request: None };
        ConfigStore::<_, 256>::open(&mut slots, 2, SCHEMA..=SCHEMA)
            .unwrap()
            .commit(SCHEMA, &stride.to_le_bytes())
            .unwrap();
        assert_eq!(read_stride(nor), stride);
    });
}

#[test]
fn capture_save_cancel_and_restart_on_shared_nor() {
    let _guard = SESSION.lock().unwrap();
    let hci = quiet_radio::controller();
    hci.command(0x0c03, &[]).unwrap();
    let mut roles = RoleSwitch::central();
    let mut nor = Nor::new(Slot::A, Slot::B, &image(Slot::A, 0x32, 5120));
    nor.bytes[CONFIG_A.start as usize..CONFIG_B.end as usize].fill(0xff);
    mic_config::discard_ram();
    FLASH.set(Some(nor));
    commit(2);
    mic_session::on_boot();
    assert_eq!(mic_config::value(), 2);
    let before = FLASH.with_borrow(|slot| {
        let nor = slot.as_ref().unwrap();
        (nor.erases.len(), nor.writes, nor.bytes.clone())
    });
    assert_eq!(command(1, 0)[2], 1);
    for (stride, generated) in [(4, 8), (8, 12)] {
        assert_eq!(command(4, stride)[2], 3);
        mic1::start_fixture(0..32);
        mic_session::poll();
        assert_eq!(count(&command(5, 0), 8), generated);
    }
    roles.request_maintenance();
    assert_eq!(
        roles.poll_radio(&hci, !mic1::running(), None).unwrap(),
        Phase::StoppingCentral
    );
    assert_eq!(restore(), Some(2));
    FLASH.with_borrow(|slot| {
        let nor = slot.as_ref().unwrap();
        assert_eq!((nor.erases.len(), nor.writes), (before.0, before.1));
        assert!(nor.bytes == before.2);
    });
    mic_session::on_disconnect();
    assert!(!mic_config::pending());
    assert_eq!(
        roles.poll_radio(&hci, !mic1::running(), None).unwrap(),
        Phase::Maintenance
    );
    let mut nor = FLASH.take().unwrap();
    assert_eq!(&nor.erases[before.0..], &[CONFIG_B.start]);
    assert_eq!(nor.writes - before.1, 2); // One body page and one commit marker.
    assert!(nor.bytes[..CONFIG_B.start as usize] == before.2[..CONFIG_B.start as usize]);
    assert!(nor.bytes[CONFIG_B.end as usize..] == before.2[CONFIG_B.end as usize..]);
    assert_eq!(read_stride(&mut nor), 8);

    let expected = cancel_upgrade(&mut nor, &mut roles, &hci);
    FLASH.set(Some(nor));
    check_next_batch();
    // The next boot must not be able to use a cached value.
    mic_config::discard_ram();
    mic_session::on_boot();
    check_next_batch();
    let nor = FLASH.take().unwrap();
    expected.check(&nor);
}

#[allow(
    clippy::mut_mut,
    reason = "load borrows the same storage handle as the OTA receiver"
)]
fn cancel_upgrade(
    mut nor: &mut Nor,
    roles: &mut RoleSwitch,
    hci: &HciController<quiet_radio::BenchRadio>,
) -> CancelledDownload {
    let journal = load(&mut nor).unwrap().unwrap();
    let candidate = image(Slot::B, 0x57, 5143);
    let expected = CancelledDownload::before(nor, &candidate);
    let trusted = manifest(&candidate).unwrap();
    let mut exit = ExitCheck {
        receiver: MaintenanceStatus::Idle,
        install: InstallState::from_readback(Some(journal.state), Slot::A, true),
        att_reply_pending: false,
    };
    {
        let mut rx = Receiver::new_ab(&mut *nor, Slot::A, trusted);
        rx.receive(&[&[1][..], &trusted[..8]].concat()).unwrap();
        for (index, data) in candidate[..DOWNLOAD_BYTES].chunks(15).enumerate() {
            let offset = u32::try_from(index * 15).unwrap().to_le_bytes();
            rx.receive(&[&[2][..], &offset, data].concat()).unwrap();
        }
        for state in [MaintenanceStatus::Receiving, MaintenanceStatus::Suspended] {
            if state == MaintenanceStatus::Suspended {
                rx.suspend();
            }
            exit.receiver = rx.maintenance_status();
            assert_eq!(exit.receiver, state);
            assert_eq!(roles.request_central(exit), Err(ExitError::TransferActive));
            assert_eq!(roles.phase(), Phase::Maintenance);
            assert!(!mic1::running());
        }
        rx.abort();
        assert_eq!(rx.maintenance_status(), MaintenanceStatus::Idle);
        let stale = [&[4][..], &trusted[..8], &4096_u32.to_le_bytes()].concat();
        assert_eq!(rx.receive(&stale), Err(Error::Invalid));
        exit.receiver = rx.maintenance_status();
        assert_eq!(exit.receiver, MaintenanceStatus::Idle);
    }
    expected.check(nor);
    let reopened = load(&mut nor).unwrap().unwrap();
    assert_eq!(reopened, journal);
    exit.install = InstallState::from_readback(Some(reopened.state), Slot::A, true);
    assert_eq!(roles.request_central(exit), Ok(Phase::StoppingMaintenance));
    let final_record = load(&mut nor).unwrap().unwrap();
    assert_eq!(final_record, journal);
    exit.install = InstallState::from_readback(Some(final_record.state), Slot::A, true);
    assert_eq!(
        roles.poll_radio(hci, true, Some(exit)).unwrap(),
        Phase::Central
    );

    expected
}

fn check_next_batch() {
    assert_eq!(mic_config::value(), 8);
    assert_eq!(command(1, 0)[2], 1);
    mic1::start_fixture(80..112);
    let batch = command(2, 0);
    assert_eq!(count(&batch, 4), 0);
    assert_eq!(batch[3], 4);
    assert_eq!(&batch[10..18], &[80, 0, 88, 0, 96, 0, 104, 0]);
    mic_session::on_disconnect();
}
