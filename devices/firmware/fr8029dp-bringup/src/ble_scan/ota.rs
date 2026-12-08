//! Explicitly armed OTA qualification on an A/B XIP application image.
use crate::ab_layout::{OTA_DEVICE_RECORD_BYTES, OTA_DEVICE_TAG, RELEASE_KEY_BYTES};
use crate::ab_ota::{
    AppBinding, BootError, Session, Timing, finish_boot_trial_checked,
    wire::{OtaLink, Reply},
};
use crate::local_maintenance::Abort;
use ble_controller::{
    AttWriteReply, ConnectionRole, ControllerError, HciController, HciError, LinkBackend,
};
use ble_host_trouble::{
    HostPacketPool,
    host::{
        att::{AttClient, AttReq},
        prelude::{
            AttErrorCode, Connection, ConnectionEvent, Error as HostError, RequestedConnParams,
            Stack, WriteEvent,
        },
    },
};
use core::{
    arch::asm,
    cell::{Cell, RefCell, RefMut},
    future::poll_fn,
    pin::pin,
    sync::atomic::{AtomicU32, Ordering},
};
use core::{future::Future, task::Poll};
use embassy_time::{Duration, with_timeout};
#[cfg(feature = "ble-gatt-dual")]
use moteframe_ota::MaintenanceStatus;
use moteframe_ota::{Error, Geometry, Medium};
use p256::ecdsa::VerifyingKey;

use crate::xip_flash::Flash;
#[used]
#[unsafe(link_section = ".dp_release_key")]
static RELEASE_KEY: [u8; RELEASE_KEY_BYTES] =
    *include_bytes!(concat!(env!("OUT_DIR"), "/dp-release-key.sec1"));
#[used]
#[unsafe(link_section = ".dp_ota_device")]
static OTA_DEVICE: [u8; OTA_DEVICE_RECORD_BYTES] =
    *include_bytes!(concat!(env!("OUT_DIR"), "/dp-device-id.bin"));

#[unsafe(no_mangle)]
static fr29dp_ota_finish_acked: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_ota_trial_confirmed: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_ota_proof_status: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_ota_abort_request: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static fr29dp_ota_abort_status: Abort = Abort::new();

pub(super) const NAME: &[u8; 8] = b"FR29DP-O";
pub(super) const RESPONSE: [u8; 22] = {
    let mut data = [0; 22];
    data[0] = 9;
    data[1] = 0x09;
    data[10] = 11;
    data[11] = 0xff;
    data[12] = 0xff;
    data[13] = 0xff;
    let mut index = 0;
    while index < 8 {
        data[index + 2] = NAME[index];
        data[index + 14] = OTA_DEVICE[OTA_DEVICE_TAG.len() + index];
        index += 1;
    }
    data
};

pub(super) struct Budget;
impl Geometry for Budget {
    const ERASE_BYTES: u32 = crate::ab_layout::SECTOR_BYTES;
    const CHECKPOINT_BYTES: u32 = Self::ERASE_BYTES;
    const ERASE_US: u32 = 80_000;
    const PROGRAM_US: u32 = 4_000;
}
impl Timing for Budget {
    const SCAN_US: u32 = 5_000;
    const JOURNAL_READ_US: u32 = 8_000;
    const JOURNAL_APPEND_US: u32 = 112_000;
}

pub(super) struct SessionFlash<'a>(&'a RefCell<Flash>);

impl SessionFlash<'_> {
    fn borrow(&self) -> Result<RefMut<'_, Flash>, Error> {
        self.0.try_borrow_mut().map_err(|_| Error::Media)
    }
}

impl Medium for SessionFlash<'_> {
    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<(), Error> {
        self.borrow()?.read(address, out)
    }
    fn erase(&mut self, address: u32) -> Result<(), Error> {
        self.borrow()?.erase(address)
    }
    fn program(&mut self, address: u32, data: &[u8]) -> Result<(), Error> {
        self.borrow()?.program(address, data)
    }
}

pub(super) struct Service<'a> {
    wire: RefCell<OtaLink<'a, SessionFlash<'a>, Budget>>,
    reply_in_flight: Cell<bool>,
    restart: &'a Cell<bool>,
    #[cfg(feature = "ble-gatt-dual")]
    flash: &'a RefCell<Flash>,
    #[cfg(feature = "ble-gatt-dual")]
    key: &'a VerifyingKey,
}

impl Service<'_> {
    pub(super) fn target_info(&self) -> [u8; crate::ab_ota::wire::TARGET_INFO_BYTES] {
        self.wire.borrow().target_info()
    }

    pub(super) fn can_leave(&self) -> bool {
        !self.reply_in_flight.get() && self.wire.borrow().can_leave()
    }

    pub(super) fn service_abort<B: LinkBackend>(&self, hci: &HciController<B>) {
        if fr29dp_ota_abort_request.load(Ordering::Acquire) != 0
            && fr29dp_ota_abort_request.swap(0, Ordering::AcqRel) == 1
        {
            // Route the qualification harness through the same local mailbox.
            let _ = fr29dp_ota_abort_status.request();
        }
        fr29dp_ota_abort_status
            .service(|| self.transport_detached(hci) && self.wire.borrow_mut().abort_suspended());
    }

    fn transport_detached<B: LinkBackend>(&self, hci: &HciController<B>) -> bool {
        !self.reply_in_flight.get() && !hci.has_active_connection()
    }

    #[cfg(feature = "ble-gatt-dual")]
    pub(super) fn can_sample_cancel<B: LinkBackend>(&self, hci: &HciController<B>) -> bool {
        self.transport_detached(hci) && self.wire.borrow().waiting_for_resume()
    }

    #[cfg(feature = "ble-gatt-dual")]
    pub(super) fn status(&self) -> MaintenanceStatus {
        let status = self.wire.borrow().status();
        if status == MaintenanceStatus::Idle && self.reply_in_flight.get() {
            MaintenanceStatus::WorkPending
        } else {
            status
        }
    }

    #[cfg(feature = "ble-gatt-dual")]
    #[inline(never)]
    pub(super) fn recheck_handoff(&self) -> bool {
        if !self.can_leave() {
            return false;
        }
        let Ok(mut flash) = self.flash.try_borrow_mut() else {
            return false;
        };
        flash.check_idle_protection().is_ok()
            && crate::ab_ota::verify_central_handoff(
                &mut *flash,
                crate::xip_flash::vector_table(),
                self.key,
            )
            .is_ok()
    }
}

struct RequestInFlight<'a>(&'a Cell<bool>);

impl Drop for RequestInFlight<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

pub(super) fn release_key() -> Result<VerifyingKey, u32> {
    VerifyingKey::from_sec1_bytes(&RELEASE_KEY).map_err(|_| 43)
}

pub(super) struct MaintenanceFlash {
    medium: RefCell<Flash>,
}

impl MaintenanceFlash {
    pub(super) fn claim() -> Result<Self, u32> {
        Ok(Self {
            medium: RefCell::new(Flash::claim()?),
        })
    }

    pub(super) const fn view(&self) -> SessionFlash<'_> {
        SessionFlash(&self.medium)
    }
}

pub(super) fn open<'a>(
    view: &'a mut SessionFlash<'a>,
    key: &'a VerifyingKey,
    restart: &'a Cell<bool>,
    check_board: impl FnOnce() -> bool,
) -> Result<Service<'a>, u32> {
    let vtor = crate::xip_flash::vector_table();
    #[cfg(feature = "ble-gatt-dual")]
    let flash = view.0;
    // The runner reached here after CPU/RAM, timebase, QSPI and local radio
    // setup. No advertising, connections or alternate NOR users have started.
    match finish_boot_trial_checked(view, key, vtor, check_board, || {
        // SAFETY: This runner owns the privileged, idle PMU and QSPI paths.
        unsafe { fr8029dp_chip::boot_watchdog::disarm() }
    }) {
        Ok(true) => fr29dp_ota_trial_confirmed.store(1, Ordering::Release),
        Ok(false) => {}
        Err(BootError::Update(_)) => return Err(45),
        Err(BootError::SelfTest) => return Err(61),
        Err(BootError::Watchdog) => reset_to_supervisor(),
    }
    fr29dp_ota_finish_acked.store(0, Ordering::Relaxed);
    fr29dp_ota_proof_status.store(0, Ordering::Relaxed);
    fr29dp_ota_abort_request.store(0, Ordering::Relaxed);
    fr29dp_ota_abort_status.reset();
    #[cfg(feature = "ble-ota-unit-start")]
    let unit = Some(&super::UNIT);
    #[cfg(not(feature = "ble-ota-unit-start"))]
    let unit = None;
    let binding = AppBinding::new(&RELEASE_KEY, unit).with_ota_device(&OTA_DEVICE);
    Session::open_with_binding(view, vtor, key, Some(binding))
        .map(|session| Service {
            wire: RefCell::new(OtaLink::new(session)),
            reply_in_flight: Cell::new(false),
            restart,
            #[cfg(feature = "ble-gatt-dual")]
            flash,
            #[cfg(feature = "ble-gatt-dual")]
            key,
        })
        .map_err(|_| 44)
}

pub(super) async fn prefer_upgrade_interval<B: LinkBackend>(
    stack: &Stack<'_, ble_controller::HciControllerRef<'_, B>, HostPacketPool>,
    link: &Connection<'_, HostPacketPool>,
) {
    if link.params().conn_interval >= Duration::from_millis(150) {
        return;
    }
    // Connection timing is advisory. Each flash step independently measures
    // the actual native-clock gap. Allow clients which reject the update.
    let params = RequestedConnParams {
        min_connection_interval: Duration::from_millis(150),
        max_connection_interval: Duration::from_millis(180),
        supervision_timeout: Duration::from_secs(5),
        ..Default::default()
    };
    let _ = with_timeout(
        Duration::from_secs(2),
        link.update_connection_params(stack, &params),
    )
    .await;
}

pub(super) enum WriteLink {
    Keep,
    Close,
    Disconnected,
}

// Both the receive and reply paths continue polling the shared Host.
pub(super) async fn write<B: LinkBackend>(
    hci: &HciController<B>,
    link: &Connection<'_, HostPacketPool>,
    ota: &Service<'_>,
    event: WriteEvent<'_, '_, HostPacketPool>,
) -> Result<WriteLink, HostError> {
    ota.reply_in_flight.set(true);
    let _request = RequestInFlight(&ota.reply_in_flight);
    let handle = event.handle();
    let mut frame = [0_u8; 20];
    let length = match event.payload().incoming() {
        AttClient::Request(AttReq::Write { data, .. })
            if !data.is_empty() && data.len() <= frame.len() =>
        {
            frame[..data.len()].copy_from_slice(data);
            data.len()
        }
        AttClient::Request(AttReq::Write { .. }) => 0,
        _ => {
            event
                .reject(AttErrorCode::REQUEST_NOT_SUPPORTED)?
                .send()
                .await;
            return Ok(WriteLink::Keep);
        }
    };
    let request = &frame[..length];
    let work = poll_fn(|_| {
        ota.wire
            .borrow_mut()
            .poll_write(request, |needed| hci.work_window_us() >= needed)
    });
    let decision = match with_timeout(Duration::from_secs(8), until_disconnected(link, work)).await
    {
        Ok(Some(reply)) => reply,
        Ok(None) => {
            drop(event.into_payload());
            return Ok(WriteLink::Disconnected);
        }
        Err(_) => {
            ota.wire.borrow_mut().disconnected();
            Reply::Retry
        }
    };
    let expected = match decision {
        Reply::Accepted => AttWriteReply::Accepted,
        Reply::Rejected | Reply::Retry => AttWriteReply::Rejected { handle },
    };
    let Ok(mut receipt) = hci.arm_att_write_receipt(link.handle().raw(), expected) else {
        drop(event.into_payload());
        return Ok(WriteLink::Close);
    };
    let response = match decision {
        Reply::Accepted => event.accept_unprocessed(),
        Reply::Rejected => event.reject(AttErrorCode::VALUE_NOT_ALLOWED),
        Reply::Retry => event.reject(AttErrorCode::INSUFFICIENT_RESOURCES),
    }?;
    let drain = async {
        response.send().await;
        receipt.wait().await
    };
    if !matches!(
        with_timeout(Duration::from_secs(3), drain).await,
        Ok(Ok(()))
    ) {
        return Ok(WriteLink::Close);
    }
    let retire = ota.wire.borrow_mut().reply_acknowledged(request, decision);
    if retire && request == [3] {
        ota.restart.set(true);
        fr29dp_ota_finish_acked.fetch_add(1, Ordering::Release);
    }
    if retire || decision == Reply::Retry {
        Ok(WriteLink::Close)
    } else {
        Ok(WriteLink::Keep)
    }
}

async fn until_disconnected<T>(
    link: &Connection<'_, HostPacketPool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut end = pin!(wait_for_disconnect(link));
    let mut work = pin!(work);
    poll_fn(|cx| {
        if end.as_mut().poll(cx).is_ready() {
            Poll::Ready(None)
        } else {
            work.as_mut().poll(cx).map(Some)
        }
    })
    .await
}

async fn wait_for_disconnect(link: &Connection<'_, HostPacketPool>) {
    while !matches!(link.next().await, ConnectionEvent::Disconnected { .. }) {}
}

pub(super) async fn close<B: LinkBackend>(
    hci: &HciController<B>,
    link: &Connection<'_, HostPacketPool>,
) -> Result<(), HostError> {
    link.disconnect();
    if with_timeout(Duration::from_millis(500), wait_for_disconnect(link))
        .await
        .is_ok()
    {
        return Ok(());
    }
    let mut ended = pin!(wait_for_disconnect(link));
    with_timeout(
        Duration::from_secs(2),
        poll_fn(|cx| {
            if ended.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Ok(()));
            }
            match hci.retire_link_for_handoff(ConnectionRole::Peripheral) {
                Ok(()) | Err(HciError::Controller(ControllerError::Capacity)) => Poll::Pending,
                Err(_) => Poll::Ready(Err(HostError::Other)),
            }
        }),
    )
    .await
    .map_err(|_| HostError::Other)?
}

pub(super) async fn after_disconnect<B: LinkBackend>(
    hci: &HciController<B>,
    ota: &Service<'_>,
) -> Result<bool, HostError> {
    ota.wire.borrow_mut().disconnected();
    with_timeout(
        Duration::from_secs(2),
        poll_fn(|_| match hci.radio_quiet() {
            Ok(true) => Poll::Ready(Ok(())),
            Ok(false) => Poll::Pending,
            Err(_) => Poll::Ready(Err(HostError::Other)),
        }),
    )
    .await
    .map_err(|_| HostError::Other)??;
    let mut wire = ota.wire.borrow_mut();
    if wire.restart_ready() {
        return Ok(true);
    }
    let status = match wire.verify_while_idle() {
        Ok(false) => return Ok(false),
        Ok(true) => 1,
        Err(_) => 2,
    };
    fr29dp_ota_proof_status.store(status, Ordering::Release);
    Ok(false)
}

pub(super) fn reset_to_supervisor() -> ! {
    const AIRCR: *mut u32 = 0xe000_ed0c as *mut u32;
    // SAFETY: A verified FINISH receipt reached radio cleanup, or application
    // confirmation could not disarm its watchdog before radio startup. Each
    // case has ended all Flash operations before issuing SYSRESETREQ.
    unsafe {
        asm!("cpsid i", "dsb sy", options(nostack, preserves_flags));
        let grouping = AIRCR.read_volatile() & (7 << 8);
        AIRCR.write_volatile(0x05fa_0004 | grouping);
        asm!("dsb sy", "2: wfi", "b 2b", options(noreturn, nostack));
    }
}
