//! Exercise the foreground MIC command handler with a simulated ADC and store.
#[path = "../src/capture_buffer.rs"]
mod capture_buffer;
#[path = "../src/mic_session.rs"]
mod mic_session;

#[cfg(all(feature = "ble-ota-role-switch", feature = "qspi-config"))]
#[path = "common/mic_ota.rs"]
mod mic_ota;

const MIC1: () = ();

mod mic1 {
    use std::{cell::Cell, cell::RefCell, collections::VecDeque};

    #[allow(dead_code)]
    pub const SAMPLE_RATE_HZ: u32 = 200;
    thread_local! {
        static FIFO: RefCell<VecDeque<u16>> = RefCell::default();
        static RUNNING: Cell<bool> = const { Cell::new(false) };
        static FULL: Cell<bool> = const { Cell::new(false) };
    }

    pub fn start_fixture(samples: core::ops::Range<u16>) {
        assert!(RUNNING.get());
        FIFO.with_borrow_mut(|q| q.extend(samples));
        FULL.set(true);
    }

    pub unsafe fn init((): ()) -> bool {
        assert!(!RUNNING.replace(true));
        true
    }

    pub unsafe fn poll_sample() -> Option<u16> {
        assert!(RUNNING.get());
        FIFO.with_borrow_mut(VecDeque::pop_front)
    }

    pub unsafe fn take_overflow() -> bool {
        FULL.replace(false)
    }

    pub unsafe fn stop() {
        assert!(RUNNING.replace(false));
    }

    pub fn running() -> bool {
        RUNNING.get()
    }
}

mod mic_config {
    use std::cell::Cell;

    thread_local! {
        static ACTIVE: Cell<u16> = const { Cell::new(0) };
        static DIRTY: Cell<bool> = const { Cell::new(false) };
        static SAVED: Cell<u16> = const { Cell::new(2) };
        static SAVES: Cell<usize> = const { Cell::new(0) };
    }

    pub fn value() -> u16 {
        ACTIVE.get()
    }

    pub fn pending() -> bool {
        DIRTY.get()
    }

    #[cfg(all(feature = "ble-ota-role-switch", feature = "qspi-config"))]
    pub fn discard_ram() {
        ACTIVE.set(0);
        DIRTY.set(false);
        SAVED.set(2);
        SAVES.set(0);
    }

    pub fn restore() {
        #[cfg(all(feature = "ble-ota-role-switch", feature = "qspi-config"))]
        if let Some(stride) = super::mic_ota::restore() {
            ACTIVE.set(stride);
            return;
        }
        ACTIVE.set(SAVED.get());
    }

    pub fn apply(value: u16) {
        ACTIVE.set(value);
        DIRTY.set(true);
    }

    pub fn maintenance() {
        assert!(!super::mic1::running(), "ADC must stop before maintenance");
        if DIRTY.get() {
            #[cfg(all(feature = "ble-ota-role-switch", feature = "qspi-config"))]
            super::mic_ota::commit(ACTIVE.get());
            SAVED.set(ACTIVE.get());
            SAVES.set(SAVES.get() + 1);
            DIRTY.set(false);
        }
    }

    pub fn persisted() -> (u16, usize) {
        (SAVED.get(), SAVES.get())
    }
}

fn command(op: u8, arg: u16) -> [u8; 20] {
    let [lo, hi] = arg.to_le_bytes();
    let mut out = [0xff; 20];
    assert!(mic_session::request(&[0xad, op, lo, hi], &mut out));
    assert_eq!(out[..2], [0xad, op]);
    out
}

fn count(frame: &[u8; 20], offset: usize) -> u32 {
    u32::from_le_bytes(core::array::from_fn(|i| frame[offset + i]))
}

// mic_session's capture is process-global even though the mock ADC is thread-local.
static SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn ring_wrap_decimation_and_deferred_save_across_stop() {
    let _session = SESSION.lock().unwrap_or_else(|err| panic!("{err}"));
    mic_session::on_boot();
    assert_eq!(mic_config::value(), 2);
    assert_eq!(command(1, 0)[2], 1);
    mic1::start_fixture(0..64);
    mic_session::poll();
    mic_session::poll();
    let initial = command(5, 0);
    assert_eq!(count(&initial, 4), 64);
    assert_eq!(count(&initial, 8), 32);
    assert_eq!(count(&initial, 12), 0);
    assert_eq!(initial[3], 32);
    assert_eq!(initial[16..18], 1u16.to_le_bytes());

    // Four more retained samples overwrite exactly the oldest four entries.
    mic1::start_fixture(64..72);
    mic_session::poll();
    mic_session::poll();
    let full = command(5, 0);
    assert_eq!(count(&full, 4), 72);
    assert_eq!(count(&full, 8), 36);
    assert_eq!(count(&full, 12), 4);
    assert_eq!(full[16..18], 2u16.to_le_bytes());

    // Read across the ring boundary, then verify the partially filled final notification.
    let mut sequence = 4;
    while sequence < 36 {
        let packet = command(2, 0);
        assert_eq!(count(&packet, 4), sequence);
        assert_eq!(u32::from(packet[3]), (36 - sequence).min(5));
        let (samples, _) = packet[10..].as_chunks::<2>();
        for &sample in samples.iter().take(usize::from(packet[3])) {
            assert_eq!(u32::from(u16::from_le_bytes(sample)), sequence * 2);
            sequence += 1;
        }
    }
    assert_eq!(command(2, 0)[3], 0);
    assert_eq!(command(4, 3)[2], 3);
    assert_eq!(mic_config::persisted(), (2, 0));
    let stopped = command(3, 0);
    assert_eq!(stopped[2], 2);
    assert_eq!(stopped[18..20], 3u16.to_le_bytes());
    assert_eq!(mic_config::persisted(), (2, 0));
    assert!(!mic1::running());
    mic_session::on_disconnect();
    assert_eq!(mic_config::persisted(), (3, 1));
    assert_eq!(command(5, 0)[2], 0);
}

#[cfg(feature = "ble-ota-role-switch")]
#[path = "common/quiet_radio.rs"]
mod quiet_radio;

#[cfg(feature = "ble-ota-role-switch")]
#[test]
#[allow(clippy::unwrap_used, reason = "fixture setup and handoff must succeed")]
fn capture_cancels_maintenance_and_resumes_with_the_latest_stride() {
    use fr8029d_bringup::ota_roles::{ExitCheck, ExitError, InstallState, Phase, RoleSwitch};
    use moteframe_ota::MaintenanceStatus;
    let _session = SESSION.lock().unwrap();
    let hci = quiet_radio::controller();
    hci.command(0x0c03, &[]).unwrap();
    let mut roles = RoleSwitch::central();
    mic_session::on_boot();
    assert_eq!(command(1, 0)[2], 1);
    let mut generated = 0;
    for (segment, stride) in (1_u16..).zip([2, 4, 8]) {
        assert_eq!(command(4, stride)[2], 3);
        mic1::start_fixture(0..32);
        mic_session::poll();
        generated += 32 / u32::from(stride);
        let status = command(5, 0);
        assert_eq!(status[18..20], stride.to_le_bytes());
        assert_eq!(count(&status, 4), 32 * u32::from(segment));
        assert_eq!(count(&status, 8), generated);
        assert_eq!(u32::from(status[3]), generated);
        assert_eq!(count(&status, 12), 0);
        // The fixture raises one FIFO-full observation per segment.
        assert_eq!(status[16..18], segment.to_le_bytes());
        assert_eq!(mic_config::persisted(), (2, 0));
    }
    // Host-only policy: the old application stays live until disconnect drains it.
    roles.request_maintenance();
    assert_eq!(
        roles.poll_radio(&hci, !mic1::running(), None).unwrap(),
        Phase::StoppingCentral
    );
    assert_eq!(mic_config::persisted(), (2, 0));
    mic_session::on_disconnect();
    assert_eq!(mic_config::persisted(), (8, 1));
    assert_eq!(
        roles.poll_radio(&hci, !mic1::running(), None).unwrap(),
        Phase::Maintenance
    );
    let idle = ExitCheck {
        receiver: MaintenanceStatus::Idle,
        install: InstallState::Idle,
        att_reply_pending: false,
    };
    assert_eq!(
        roles.request_central(ExitCheck {
            att_reply_pending: true,
            ..idle
        }),
        Err(ExitError::AttReplyPending)
    );
    assert!(!mic1::running());
    assert_eq!(roles.request_central(idle), Ok(Phase::StoppingMaintenance));
    assert_eq!(
        roles.poll_radio(&hci, true, Some(idle)).unwrap(),
        Phase::Central
    );
    assert_eq!(command(1, 0)[2], 1);
    mic1::start_fixture(80..112);
    mic_session::poll();
    let batch = command(2, 0);
    assert_eq!(count(&batch, 4), 0);
    assert_eq!(batch[3], 4);
    assert_eq!(&batch[10..18], &[80, 0, 88, 0, 96, 0, 104, 0]);
    mic_session::on_disconnect();
    assert_eq!(mic_config::persisted(), (8, 1));
}
