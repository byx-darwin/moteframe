//! Single Host and radio shared by the product roles.
#[cfg(feature = "ble-ab-ota")]
use super::ota;
use super::{central, central::gatt, gatt_time as time, peripheral};
use crate::board_work::{BoardWork, WorkWindow};
#[cfg(feature = "ble-ab-ota")]
use crate::local_maintenance::{CentralRequests, Control};
use ble_controller::{
    Advertisement, ConnectionRole, Controller, ControllerError, HciController, HciError,
    Initiation, LinkBackend, LinkEvent, LinkFrame, RandomAddress, TxAdmission, Version,
};
use ble_host_trouble::{HostPacketPool, Resources, build, host::prelude::Stack, poll_host_runners};
use core::{
    cell::{Cell, RefCell},
    fmt,
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicU32, Ordering},
    task::{Context, Poll, Waker},
};
use embassy_time::{Duration, Instant, with_timeout};
use fr8029dp_chip::radio::RadioProfile;

pub(super) const COMMAND: u32 = u32::from_le_bytes(*b"GTD1");
const CENTRAL: u32 = 1;
const MAINTENANCE: u32 = 2;
const STOP: u32 = 3;
const DRAINING_CENTRAL: u32 = 3;
const DRAINING_PERIPHERAL: u32 = 4;
const HOST: u32 = 32;
const CLOCK: u32 = 36;
const HANDOFF: u32 = 41;
#[cfg(feature = "ble-ab-ota")]
const CENTRAL_INTERRUPTED: u32 = 27;

#[unsafe(no_mangle)]
static fr29dp_dual_role_request: AtomicU32 = AtomicU32::new(MAINTENANCE);
#[unsafe(no_mangle)]
static fr29dp_dual_status: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_dual_phase: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static fr29dp_dual_central_result: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "ble-ab-ota")]
#[unsafe(no_mangle)]
static fr29dp_dual_handoff_denied: AtomicU32 = AtomicU32::new(0);

pub(super) fn cancel_central_open() -> bool {
    fr29dp_dual_phase.load(Ordering::Relaxed) == CENTRAL && requested() != CENTRAL
}

fn requested() -> u32 {
    match fr29dp_dual_role_request.load(Ordering::Acquire) {
        CENTRAL => CENTRAL,
        STOP => STOP,
        _ => MAINTENANCE,
    }
}

struct Radio<'a> {
    profile: &'a RadioProfile,
    diag: &'a central::Report<'a>,
    input: &'a Cell<Option<central::Input>>,
    active: Option<Active<'a>>,
}

#[allow(
    clippy::large_enum_variant,
    reason = "Share one allocation-free storage slot between the exclusive radio owners"
)]
enum Active<'a> {
    Central(gatt::Radio<'a>),
    Peripheral(peripheral::Radio),
}

impl fmt::Debug for Radio<'_> {
    fn fmt(&self, format: &mut fmt::Formatter<'_>) -> fmt::Result {
        format.debug_struct("Radio").finish_non_exhaustive()
    }
}

impl LinkBackend for Radio<'_> {
    type Error = u32;

    fn work_window_us(&mut self) -> u32 {
        match &mut self.active {
            Some(Active::Central(radio)) => radio.work_window_us(),
            Some(Active::Peripheral(radio)) => radio.work_window_us(),
            None => 0,
        }
    }

    fn advertising_work_window_us(&mut self) -> u32 {
        match &mut self.active {
            Some(Active::Peripheral(radio)) => radio.advertising_work_window_us(),
            _ => 0,
        }
    }

    fn reset(&mut self) -> Result<(), u32> {
        self.stop()
    }

    fn advertise(&mut self, config: &Advertisement) -> Result<(), u32> {
        if self.active.is_some() {
            return Err(HANDOFF);
        }
        // SAFETY: Only this backend owns the initialized baseband. The previous
        // role released its scheduler records before clearing active.
        let mut radio = unsafe { peripheral::Radio::new(self.profile.event_timing()) };
        radio.advertise(config)?;
        self.active = Some(Active::Peripheral(radio));
        Ok(())
    }

    fn initiate(&mut self, command: &Initiation) -> Result<bool, u32> {
        if self.active.is_some() {
            return Ok(false);
        }
        let Some(input) = self.input.take() else {
            return Ok(false);
        };
        let mut radio = gatt::Radio::new(input, self.profile, self.diag);
        let accepted = radio.initiate(command)?;
        if accepted {
            self.active = Some(Active::Central(radio));
        }
        Ok(accepted)
    }

    fn cancel_initiation(&mut self) -> Result<bool, u32> {
        if let Some(Active::Central(radio)) = &mut self.active
            && radio.cancel_initiation()?
        {
            self.active = None;
            return Ok(true);
        }
        Ok(false)
    }

    fn stop(&mut self) -> Result<(), u32> {
        match &mut self.active {
            Some(Active::Central(radio)) => radio.stop()?,
            Some(Active::Peripheral(radio)) => radio.stop()?,
            None => {}
        }
        self.active = None;
        Ok(())
    }

    fn transmit(&mut self, token: u32, frame: LinkFrame) -> Result<TxAdmission, u32> {
        match &mut self.active {
            Some(Active::Central(radio)) => radio.transmit(token, frame),
            Some(Active::Peripheral(radio)) => radio.transmit(token, frame),
            None => Ok(TxAdmission::Busy),
        }
    }

    fn poll(&mut self) -> Result<Option<LinkEvent>, u32> {
        let event = match &mut self.active {
            Some(Active::Central(radio)) => radio.poll()?,
            Some(Active::Peripheral(radio)) => radio.poll()?,
            None => return Ok(None),
        };
        if matches!(event, Some(LinkEvent::InitiationFailed(_))) {
            // The Central backend already reset and returned packet RAM.
            self.active = None;
        }
        Ok(event)
    }

    fn connection_update(&mut self, bytes: &[u8]) -> Result<(), u32> {
        match &mut self.active {
            Some(Active::Central(radio)) => radio.connection_update(bytes),
            Some(Active::Peripheral(radio)) => radio.connection_update(bytes),
            None => Err(HANDOFF),
        }
    }

    fn channel_map(&mut self, bytes: &[u8]) -> Result<(), u32> {
        match &mut self.active {
            Some(Active::Central(radio)) => radio.channel_map(bytes),
            Some(Active::Peripheral(radio)) => radio.channel_map(bytes),
            None => Err(HANDOFF),
        }
    }
}

pub(super) fn service(board: &mut impl BoardWork) {
    peripheral::clear_observations();
    fr29dp_dual_status.store(1, Ordering::Release);
    fr29dp_dual_central_result.store(0, Ordering::Relaxed);
    #[cfg(feature = "ble-ab-ota")]
    fr29dp_dual_handoff_denied.store(0, Ordering::Relaxed);
    let result = qualify(board);
    fr29dp_dual_phase.store(0, Ordering::Release);
    fr29dp_dual_role_request.store(MAINTENANCE, Ordering::Release);
    fr29dp_dual_status.store(result.map_or_else(|error| error, |()| 6), Ordering::Release);
}

fn qualify(board: &mut impl BoardWork) -> Result<(), u32> {
    if super::recovery_failed() {
        return Err(16);
    }
    let profile = super::unit_profile()?;
    time::start().ok_or(CLOCK)?;
    #[cfg(feature = "ble-ab-ota")]
    let restart = Cell::new(false);
    let result = super::initialize(&profile).and_then(|()| {
        let result = drive(
            &profile,
            board,
            #[cfg(feature = "ble-ab-ota")]
            &restart,
        );
        super::recover(&profile)?;
        #[cfg(feature = "ble-ab-ota")]
        if restart.get() {
            time::stop();
            ota::reset_to_supervisor();
        }
        result
    });
    time::stop();
    result
}

#[inline(never)]
fn drive(
    profile: &RadioProfile,
    board: &mut impl BoardWork,
    #[cfg(feature = "ble-ab-ota")] restart: &Cell<bool>,
) -> Result<(), u32> {
    #[cfg(feature = "ble-ab-ota")]
    let (key, flash) = (ota::release_key()?, ota::MaintenanceFlash::claim()?);
    #[cfg(feature = "ble-ab-ota")]
    let mut media = flash.view();
    #[cfg(feature = "ble-ab-ota")]
    let ota = ota::open(&mut media, &key, restart, || board.check_trial())?;
    // Scan checkpoints and the foreground work window borrow the same board
    // on this task. Each callback releases its borrow before the next poll.
    let board = RefCell::new(board);
    #[cfg(feature = "ble-ab-ota")]
    let central = CentralRequests::new(super::LOCAL_ADDRESS);
    #[cfg(feature = "ble-ab-ota")]
    let poll_local = || {
        board.borrow_mut().local_control(Control::new(
            &fr29dp_dual_role_request,
            &fr29dp_dual_phase,
            &fr29dp_dual_handoff_denied,
            &ota::fr29dp_ota_abort_status,
            &central,
            &fr29dp_dual_central_result,
            ota.status(),
        ));
    };
    #[cfg(feature = "ble-ab-ota")]
    let diag = &central::Report(Some(&poll_local));
    #[cfg(not(feature = "ble-ab-ota"))]
    let diag = &central::REPORT;
    let input = Cell::new(None);
    let radio = Radio {
        profile,
        diag,
        input: &input,
        active: None,
    };
    let hci =
        HciController::new_with_external_wake(Controller::new(radio, Version::new(8, 0xffff, 1)));
    let mut resources = Resources::new();
    let stack = build(
        hci.borrowed(),
        &mut resources,
        RandomAddress::new(super::LOCAL_ADDRESS).map_err(|_| HOST)?,
    );
    let (mut rx, mut controller, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run());
    let mut controller = pin!(controller.run());
    let mut tx = pin!(async {
        loop {
            let result = tx.run().await;
            // Drop a stale ACL write racing the final disconnection event.
            if !matches!(
                result,
                Err(ble_host_trouble::host::prelude::BleHostError::Controller(
                    HciError::Controller(ControllerError::State)
                ))
            ) {
                return result;
            }
        }
    });
    let mut application = pin!(roles(
        &stack,
        &hci,
        &input,
        #[cfg(feature = "ble-ab-ota")]
        &ota,
        #[cfg(feature = "ble-ab-ota")]
        &central,
    ));
    let mut cx = Context::from_waker(Waker::noop());
    let mut last = 0;
    let mut frozen = 0;
    #[cfg(feature = "ble-service-timing")]
    let mut timing = time::timing::Window::start();
    loop {
        let now = time::wake_due();
        if now == last {
            frozen += 1;
            if frozen == 4096 {
                #[cfg(feature = "ble-service-timing")]
                timing.invalidate();
                return Err(CLOCK);
            }
        } else {
            last = now;
            frozen = 0;
        }
        #[cfg(feature = "ble-service-timing")]
        timing.poll(now);
        hci.service().map_err(controller_error)?;
        if let Poll::Ready(result) =
            poll_host_runners(rx.as_mut(), tx.as_mut(), controller.as_mut(), &mut cx)
        {
            return result.map_err(|_| HOST);
        }
        #[cfg(feature = "ble-ab-ota")]
        {
            poll_local();
            ota.service_abort(&hci);
        }
        if let Poll::Ready(result) = application.as_mut().poll(&mut cx) {
            return result;
        }
        let desired = requested();
        let phase = fr29dp_dual_phase.load(Ordering::Acquire);
        let stable = matches!(desired, CENTRAL | MAINTENANCE) && phase == desired;
        #[cfg(feature = "ble-ab-ota")]
        let normal_work = stable && ota.can_leave();
        #[cfg(not(feature = "ble-ab-ota"))]
        let normal_work = stable;
        let sample_us = || hci.board_work_window_us(super::IDLE_BOARD_WORK_US);
        WorkWindow::offer(normal_work, &sample_us, |window| {
            board.borrow_mut().step(window.with_time(now));
        });
        #[cfg(feature = "ble-ab-ota")]
        WorkWindow::offer(
            !normal_work && phase == MAINTENANCE && ota.can_sample_cancel(&hci),
            &sample_us,
            |window| board.borrow_mut().maintenance_input(window.with_time(now)),
        );
    }
}

async fn roles<'radio>(
    stack: &Stack<'_, ble_controller::HciControllerRef<'_, Radio<'radio>>, HostPacketPool>,
    hci: &HciController<Radio<'radio>>,
    input: &Cell<Option<central::Input>>,
    #[cfg(feature = "ble-ab-ota")] ota: &ota::Service<'_>,
    #[cfg(feature = "ble-ab-ota")] central: &CentralRequests,
) -> Result<(), u32> {
    let mut role = requested();
    #[cfg(feature = "ble-ab-ota")]
    {
        role = check_handoff(role, ota, central);
    }
    loop {
        let (departing, phase, claimed) = match role {
            STOP => return Ok(()),
            CENTRAL => {
                gatt::clear_phase();
                #[cfg(feature = "ble-service-timing")]
                central::clear_timing();
                fr29dp_dual_phase.store(CENTRAL, Ordering::Release);
                fr29dp_dual_central_result.store(1, Ordering::Relaxed);
                let claimed = {
                    let mut client = pin!(async {
                        #[cfg(feature = "ble-ab-ota")]
                        let selected = central.take();
                        #[cfg(feature = "ble-ab-ota")]
                        let profile = selected.as_ref().and_then(|attempt| attempt.profile());
                        #[cfg(feature = "ble-ab-ota")]
                        let selected = selected.map(Into::into);
                        #[cfg(not(feature = "ble-ab-ota"))]
                        let selected = None;
                        let request = selected.map_or_else(central::take_input, Ok)?;
                        let peer = gatt::peer(&request);
                        input.set(Some(request));
                        gatt::exchange(
                            stack,
                            peer,
                            ble_host_trouble::central_probe::EchoCheck::Complete,
                            #[cfg(feature = "ble-ab-ota")]
                            profile.map(|profile| (profile, central.gatt())),
                        )
                        .await
                    });
                    let mut completed = false;
                    poll_fn(|cx| {
                        if requested() != CENTRAL {
                            #[cfg(feature = "ble-ab-ota")]
                            if !completed {
                                fr29dp_dual_central_result
                                    .store(CENTRAL_INTERRUPTED, Ordering::Release);
                            }
                            return Poll::Ready(disconnect(stack));
                        }
                        #[cfg(feature = "ble-ab-ota")]
                        if completed && central.has_pending() {
                            return Poll::Ready(disconnect(stack));
                        }
                        if !completed && let Poll::Ready(result) = client.as_mut().poll(cx) {
                            fr29dp_dual_central_result.store(
                                result.map_or_else(|error| error, |()| 6),
                                Ordering::Release,
                            );
                            completed = true;
                        }
                        Poll::Pending
                    })
                    .await
                };
                input.take();
                (ConnectionRole::Central, DRAINING_CENTRAL, claimed)
            }
            _ => {
                fr29dp_dual_phase.store(MAINTENANCE, Ordering::Release);
                let mut server = pin!(peripheral::serve(
                    stack,
                    #[cfg(feature = "ble-ab-ota")]
                    hci,
                    #[cfg(feature = "ble-ab-ota")]
                    ota,
                ));
                let claimed = poll_fn(|cx| {
                    let leave = requested() != MAINTENANCE;
                    #[cfg(feature = "ble-ab-ota")]
                    let leave = leave && ota.can_leave();
                    if leave {
                        return Poll::Ready(Ok(Some(disconnect(stack))));
                    }
                    server
                        .as_mut()
                        .poll(cx)
                        .map(|result| result.map(|()| None).map_err(|_| HOST))
                })
                .await?;
                let Some(claimed) = claimed else {
                    return Ok(());
                };
                (ConnectionRole::Peripheral, DRAINING_PERIPHERAL, claimed)
            }
        };
        fr29dp_dual_phase.store(phase, Ordering::Release);
        drain(hci, departing, claimed).await?;
        role = requested();
        #[cfg(feature = "ble-ab-ota")]
        match departing {
            ConnectionRole::Peripheral => {
                // Recheck Flash after retiring the maintenance radio.
                role = check_handoff(role, ota, central);
            }
            ConnectionRole::Central if role != CENTRAL => central.discard(),
            ConnectionRole::Central => {}
        }
    }
}

#[cfg(feature = "ble-ab-ota")]
fn check_handoff(request: u32, ota: &ota::Service<'_>, central: &CentralRequests) -> u32 {
    if request == MAINTENANCE || ota.recheck_handoff() {
        return request;
    }
    central.discard();
    fr29dp_dual_handoff_denied.fetch_add(1, Ordering::Release);
    let _ = fr29dp_dual_role_request.compare_exchange(
        request,
        MAINTENANCE,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
    MAINTENANCE
}

fn disconnect<C: ble_host_trouble::host::Controller>(stack: &Stack<'_, C, HostPacketPool>) -> bool {
    if let Some(link) = stack.connections().next() {
        link.disconnect();
        return true;
    }
    false
}

async fn drain(
    hci: &HciController<Radio<'_>>,
    role: ConnectionRole,
    claimed: bool,
) -> Result<(), u32> {
    let graceful_until = Instant::now() + Duration::from_millis(500);
    with_timeout(
        Duration::from_secs(2),
        poll_fn(|_| {
            if !claimed || Instant::now() >= graceful_until {
                match hci.retire_link_for_handoff(role) {
                    Ok(()) => {}
                    Err(HciError::Controller(ControllerError::Capacity)) => return Poll::Pending,
                    Err(error) => return Poll::Ready(Err(controller_error(error))),
                }
            }
            match hci.radio_quiet() {
                Ok(false) => Poll::Pending,
                Ok(true) => Poll::Ready(Ok(())),
                Err(error) => Poll::Ready(Err(controller_error(error))),
            }
        }),
    )
    .await
    .map_err(|_| HANDOFF)?
}

fn controller_error(error: HciError<u32>) -> u32 {
    match error {
        HciError::Controller(ControllerError::Backend(code)) => code,
        _ => HOST,
    }
}
