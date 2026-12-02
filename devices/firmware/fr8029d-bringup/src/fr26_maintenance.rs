//! Dedicated FR8026D XIP maintenance entry, using the board's provisioned NOR region.
use ble_controller::{
    Controller, ControllerError, HciController, HciControllerRef, HciError, LinkBackend,
};
use ble_host_trouble::{HostPacketPool, Resources, build, host::prelude::*, poll_host_runners};
use core::{
    arch::asm,
    future::{Future, poll_fn},
    pin::pin,
    ptr,
    task::{Poll, Waker},
};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use fr8026d_bringup::{
    ble_ota::{Profile, SessionEnd, Uuids, WorkWindow},
    product::hardware::{Maintenance, ProductReceiver, receiver},
};
use fr8026d_chip::radio::{self, RadioProfile};
use fr8029d_bringup::gatt_runner::{GattIdentity, GattReport, GattRunError};
use moteframe_wearable_protocol::{Authenticator, SoftwareAuth, Status};

const CREDENTIALS: usize =
    0x1000_0000 + include!(concat!(env!("OUT_DIR"), "/fr26-credential-offset.rs"));
const INTERVAL_US: u64 = include!(concat!(env!("OUT_DIR"), "/fr26-maintenance-interval.rs"));
unsafe extern "C" {
    static __stack_top: u8;
    static mut __fr26_radio_vectors: [u32; 80];
}

/// SRAM-only terminal callback for a NOR controller whose idle state is unknown.
#[unsafe(link_section = ".ramfunc.fr26_radio_stall")]
#[unsafe(no_mangle)]
pub extern "C" fn __fr26_radio_stall() -> ! {
    // SAFETY: This terminal path masks configurable IRQs and executes entirely in SRAM.
    unsafe {
        asm!("cpsid i", "2: wfi", "b 2b", options(noreturn, nostack));
    }
}

pub(super) fn initialize_radio(profile: RadioProfile) -> Result<(), radio::Error> {
    // SAFETY: Reset copied .ramfunc and masked interrupts. The linker reserves an
    // aligned SRAM0 shadow in .bss. The fault vectors point to an SRAM-only stop.
    unsafe {
        let vtor = 0xe000_ed08 as *mut u32;
        let saved = ptr::read_volatile(vtor);
        let shadow = (&raw mut __fr26_radio_vectors).cast::<u32>();
        // No vector consults XIP while the flash controller is busy. The normal
        // XIP table remains executable even before startup copies .ramfunc.
        let stall = __fr26_radio_stall as *const () as u32;
        ptr::write_volatile(shadow, (&raw const __stack_top) as u32);
        for index in 1..80 {
            ptr::write_volatile(shadow.add(index), stall);
        }
        ptr::write_volatile(vtor, shadow as u32);
        asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
        let result = radio::initialize_from_unit_xip(profile, __fr26_radio_stall);
        ptr::write_volatile(vtor, saved);
        asm!("dsb sy", "isb sy", options(nostack, preserves_flags));
        result
    }
}

fn field<const N: usize>(offset: usize) -> [u8; N] {
    // SAFETY: All call sites specify fixed fields inside the same factory record;
    // build.rs verified its entire span lies in a reserved, read-only board region.
    core::array::from_fn(|i| unsafe { ptr::read_volatile((CREDENTIALS + offset + i) as *const u8) })
}

pub(super) fn address() -> [u8; 6] {
    field(4)
}

struct Window;
impl WorkWindow for Window {
    fn now_ms(&self) -> u64 {
        embassy_time::Instant::now().as_millis()
    }
    fn register(&mut self, waker: &Waker) {
        // Radio IRQs also repoll this foreground. A timer covers security changes,
        // time-only progress and readback steps that returned Pending after work.
        embassy_time_driver::schedule_wake(
            embassy_time::Instant::now().as_ticks().saturating_add(2000),
            waker,
        );
    }
    fn reserve(&mut self, us: u32) -> bool {
        let deadline = crate::gatt_board_wake::radio_deadline();
        crate::gatt_board_wake::snapshot()
            .is_some_and(|now| fr8029d_bringup::wake::connection_work_fits(now, deadline, us))
    }
}

fn credentials() -> Option<(Uuids, [u8; 16], [u8; 16])> {
    // No NOR writer is active at startup. Product ownership reserves this
    // immutable factory range for the lifetime of the maintenance image.
    // SAFETY: build.rs verifies the complete record fits the board reservation.
    let record = unsafe { &*(CREDENTIALS as *const [u8; 132]) };
    if !fr8026d_bringup::credentials::is_committed(record)
        || ble_controller::RandomAddress::new(address()).is_err()
    {
        return None;
    }
    let root = field::<16>(10);
    let upgrade = field::<16>(26);
    if [root, upgrade]
        .iter()
        .any(|x| *x == [0; 16] || *x == [0xff; 16])
    {
        return None;
    }
    let ids = Uuids {
        app_service: field(42),
        control_write: field(58),
        control_notify: field(74),
        ota_service: field(90),
        ota_write: field(106),
    };
    Some((ids, root, upgrade))
}

async fn serve_peer<B: LinkBackend<Error = u32>>(
    stack: &ble_host_trouble::host::Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    conn: &GattConnection<'_, '_, HostPacketPool>,
    profile: &Profile,
    receiver: &mut ProductReceiver<'_, 239>,
    auth: &mut impl Authenticator,
    upgrade: &[u8; 16],
) -> Result<SessionEnd, Error> {
    conn.raw().set_bondable(false)?;
    if !conn.raw().security_level()?.encrypted() {
        conn.raw().request_security()?;
    }
    if conn.raw().params().conn_interval.as_micros() < INTERVAL_US {
        // The central may retain its current interval. Only the live radio
        // window, checked again before each NOR step, authorizes work.
        let _ = conn
            .raw()
            .update_connection_params(
                stack,
                &RequestedConnParams {
                    min_connection_interval: embassy_time::Duration::from_micros(INTERVAL_US),
                    max_connection_interval: embassy_time::Duration::from_micros(
                        INTERVAL_US + 5000,
                    ),
                    supervision_timeout: embassy_time::Duration::from_secs(10),
                    ..Default::default()
                },
            )
            .await;
    }
    profile
        .serve(
            conn,
            receiver,
            auth,
            |id| id == upgrade,
            &mut Window,
            async |event| {
                match event {
                    GattConnectionEvent::RequestConnectionParams(request) => {
                        request.reject(stack).await.map_err(|_| Error::InvalidValue)
                    }
                    GattConnectionEvent::PassKeyConfirm(_)
                    | GattConnectionEvent::PassKeyInput
                    | GattConnectionEvent::PassKeyDisplay(_)
                    | GattConnectionEvent::OobRequest => {
                        // This maintenance image has no local user/OOB approval endpoint.
                        conn.pass_key_cancel()
                    }
                    GattConnectionEvent::BondLost | GattConnectionEvent::PairingFailed(_) => {
                        conn.raw().disconnect();
                        Ok(())
                    }
                    _ => Ok(()),
                }
            },
        )
        .await
}

fn reset_to_loader() -> ! {
    // SAFETY: The authorized central closed the link after receiving
    // FINISH and ACTIVATE responses. The NOR and journal are locked.
    // Board reset must re-enter its product loader and SRAM supervisor.
    unsafe {
        asm!("cpsid i", "dsb sy", options(nostack, preserves_flags));
        let aircr = 0xe000_ed0c as *mut u32;
        let preserved = ptr::read_volatile(aircr) & (7 << 8);
        ptr::write_volatile(aircr, 0x05fa_0004 | preserved);
        asm!("dsb sy", "2: wfi", "b 2b", options(noreturn, nostack));
    }
}

pub(super) fn run<'a, B: LinkBackend<Error = u32> + 'a>(
    backend: B,
    resources: &'a mut Resources,
    identity: GattIdentity,
    mut report: impl FnMut(GattReport) + 'a,
    board: &'a Maintenance,
) -> impl Future<Output = GattRunError<u32>> + 'a {
    let hci = HciController::new_with_external_wake(Controller::new(backend, identity.version));
    async move {
        let Some((ids, root, upgrade)) = credentials() else {
            return GattRunError::Profile;
        };
        let mut auth = SoftwareAuth::new(address(), root, || {
            let mut nonce = [0; 16];
            fr8026d_chip::trng::fill(&mut nonce).map_err(|_| Status::Unavailable)?;
            Ok(nonce)
        });
        // SAFETY: The checked board grant and stable journal designate exactly one
        // inactive slot. This foreground retains the sole board and receiver.
        let Ok(mut receiver) = (unsafe { receiver::<239>(board) }) else {
            return GattRunError::Profile;
        };
        let stack = build(hci.borrowed(), resources, identity.address);
        let (mut rx_lane, mut ctrl_lane, mut tx_lane) = stack.runner().split();
        let mut rx = pin!(rx_lane.run());
        let mut control = pin!(ctrl_lane.run());
        let mut tx = pin!(async {
            loop {
                let result = tx_lane.run().await;
                if !matches!(
                    result,
                    Err(BleHostError::Controller(HciError::Controller(
                        ControllerError::State
                    )))
                ) {
                    return result;
                }
            }
        });
        let mut app = pin!(async {
            const N: usize = GAP_SERVICE_ATTRIBUTE_COUNT + Profile::ATTRIBUTES;
            let mut table = AttributeTable::<NoopRawMutex, N>::new();
            GapConfig::default(identity.name)
                .build(&mut table)
                .map_err(GattRunError::Gap)?;
            let profile = Profile::register(&mut table, ids).map_err(|_| GattRunError::Profile)?;
            let server = AttributeServer::<_, HostPacketPool, N, 1>::new(table);
            let mut peripheral = stack.peripheral();
            let host = |e| GattRunError::Host(BleHostError::BleHost(e));
            loop {
                let advertising = peripheral
                    .advertise(
                        &AdvertisementParameters::default(),
                        Advertisement::ConnectableScannableUndirected {
                            adv_data: identity.advertising_data,
                            scan_data: &[],
                        },
                    )
                    .await
                    .map_err(GattRunError::Host)?;
                report(GattReport::Advertising);
                let conn = match advertising
                    .accept()
                    .await
                    .and_then(|c| c.with_attribute_server(&server))
                {
                    Ok(conn) => conn,
                    Err(Error::Timeout | Error::Disconnected) => continue,
                    Err(error) => return Err(host(error)),
                };
                report(GattReport::Connected);
                // Pairing and ATT failures belong to this connection. A peer may
                // disconnect at any point without stopping subsequent advertisements.
                let result =
                    serve_peer(&stack, &conn, &profile, &mut receiver, &mut auth, &upgrade).await;
                if matches!(result, Ok(SessionEnd::Activate)) {
                    reset_to_loader();
                }
                if result.is_err() && conn.raw().is_connected() {
                    conn.raw().disconnect();
                    while !matches!(conn.next().await, GattConnectionEvent::Disconnected { .. }) {}
                }
                report(GattReport::Disconnected);
            }
            #[allow(unreachable_code)]
            Ok::<(), GattRunError<u32>>(())
        });
        poll_fn(|cx| {
            if let Err(e) = hci.service() {
                return Poll::Ready(GattRunError::Host(BleHostError::Controller(e)));
            }
            if let Poll::Ready(result) =
                poll_host_runners(rx.as_mut(), tx.as_mut(), control.as_mut(), cx)
            {
                return Poll::Ready(
                    result
                        .err()
                        .map_or(GattRunError::HostStopped, GattRunError::Host),
                );
            }
            app.as_mut()
                .poll(cx)
                .map(|r| r.err().unwrap_or(GattRunError::HostStopped))
        })
        .await
    }
}
