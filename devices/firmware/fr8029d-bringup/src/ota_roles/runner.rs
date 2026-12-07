//! Single-owner Host runner for the two-role firmware profile.

pub use super::MaintenanceOta;
use super::{HandoffError, Phase, RoleSwitch};
use crate::gatt_runner::{GattIdentity, GattReport, GattRunError, serve_maintenance};
use ble_controller::{
    AdvertisingData, ConnectionRole, ControllerError, HciController, HciControllerRef, HciError,
    LinkBackend,
};
use ble_host_trouble::{
    HostPacketPool, Resources, build,
    host::prelude::{BleHostError, Error, EventHandler, Stack},
    poll_host_runners,
};
use core::{
    cell::Cell,
    convert::Infallible,
    fmt,
    future::poll_fn,
    pin::pin,
    task::{Context, Poll},
};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};

/// Role requested by the product's local maintenance entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestedRole {
    /// Run the normal Central application.
    Central,
    /// Pause Central for the Peripheral OTA service.
    Maintenance,
}

/// Local role requests and the phase reached by the foreground runner.
pub struct RoleControl {
    wanted: Cell<RequestedRole>,
    phase: Cell<Phase>,
    changed: Signal<NoopRawMutex, ()>,
}

impl fmt::Debug for RoleControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoleControl")
            .field("requested", &self.wanted.get())
            .field("phase", &self.phase.get())
            .finish_non_exhaustive()
    }
}

impl RoleControl {
    /// Select the requested boot role. Central starts after verification.
    #[must_use]
    pub const fn new(initial: RequestedRole) -> Self {
        Self {
            wanted: Cell::new(initial),
            phase: Cell::new(Phase::Maintenance),
            changed: Signal::new(),
        }
    }

    /// Update the request from the same foreground executor as the runner.
    /// An ISR must wake that executor through the board's own synchronization.
    pub fn request(&self, target: RequestedRole) {
        self.wanted.set(target);
        self.changed.signal(());
    }

    /// Read the actual current phase, including any teardown in progress.
    #[must_use]
    pub fn phase(&self) -> Phase {
        self.phase.get()
    }

    fn requested(&self, cx: &mut Context<'_>) -> RequestedRole {
        let mut changed = pin!(self.changed.wait());
        if changed.as_mut().poll(cx).is_ready() {
            // Re-register after consuming the signal if the new role must wait.
            cx.waker().wake_by_ref();
        }
        self.wanted.get()
    }
}

/// Normal Central work, polled only while Central owns the radio.
#[allow(
    async_fn_in_trait,
    reason = "The foreground Host and controller are local"
)]
pub trait CentralApplication<B: LinkBackend>: EventHandler {
    /// Scan and maintain the product link. All connection state owned by the
    /// future must be released when it is dropped on a maintenance request.
    async fn run(
        &self,
        stack: &Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    ) -> Result<Infallible, GattRunError<B::Error>>;
}

/// Run Central and Peripheral OTA on one Host and one connection slot.
///
/// Construct the controller with `new_with_external_wake`. The board drives
/// this future on the foreground executor after radio interrupts and timer
/// deadlines. Keep the same OTA receiver and journal owner across reconnects.
pub async fn run_dual_role<B: LinkBackend>(
    hci: &HciController<B>,
    resources: &mut Resources,
    identity: GattIdentity,
    control: &RoleControl,
    central: &impl CentralApplication<B>,
    ota: &impl MaintenanceOta,
    report: impl FnMut(GattReport),
) -> GattRunError<B::Error> {
    if AdvertisingData::new(identity.advertising_data).is_err() {
        return GattRunError::Host(BleHostError::BleHost(Error::InvalidValue));
    }
    let stack = build(hci.borrowed(), resources, identity.address);
    let (mut rx, mut lane, mut tx) = stack.runner().split();
    let mut rx = pin!(rx.run_with_handler(central));
    let mut lane = pin!(lane.run());
    let mut transmit = pin!(async {
        loop {
            let result = tx.run().await;
            // An ACL write queued under a retired link cannot continue.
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
    let mut roles = pin!(run_roles(
        &stack, hci, identity, control, central, ota, report
    ));
    poll_fn(|cx| {
        if let Err(error) = hci.service() {
            return Poll::Ready(radio_error(error));
        }
        if let Poll::Ready(result) =
            poll_host_runners(rx.as_mut(), transmit.as_mut(), lane.as_mut(), cx)
        {
            return Poll::Ready(
                result
                    .err()
                    .map_or(GattRunError::HostStopped, GattRunError::Host),
            );
        }
        roles.as_mut().poll(cx).map(|result| match result {
            Ok(never) => match never {},
            Err(error) => error,
        })
    })
    .await
}

async fn run_roles<B: LinkBackend>(
    stack: &Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    hci: &HciController<B>,
    identity: GattIdentity,
    control: &RoleControl,
    central: &impl CentralApplication<B>,
    ota: &impl MaintenanceOta,
    mut report: impl FnMut(GattReport),
) -> Result<Infallible, GattRunError<B::Error>> {
    let start_central = poll_fn(|cx| {
        // If the first observation is inconclusive, start the recovery service
        // and recheck the boot state through the normal maintenance exit path.
        Poll::Ready(
            control.wanted.get() == RequestedRole::Central
                && matches!(ota.poll_exit_check(cx), Poll::Ready(check) if check.permit().is_ok()),
        )
    })
    .await;
    let mut roles = if start_central {
        RoleSwitch::central()
    } else {
        RoleSwitch::maintenance()
    };
    loop {
        control.phase.set(roles.phase());
        match roles.phase() {
            Phase::Central => {
                let host_disconnect = {
                    let mut application = pin!(central.run(stack));
                    poll_fn(|cx| {
                        if control.requested(cx) == RequestedRole::Maintenance {
                            let link = stack.connections().next();
                            if let Some(link) = &link {
                                link.disconnect();
                            }
                            return Poll::Ready(Ok(link.is_some()));
                        }
                        application
                            .as_mut()
                            .poll(cx)
                            .map(|result| result.map(|never| match never {}))
                    })
                    .await?
                };
                roles.request_maintenance();
                control.phase.set(roles.phase());
                finish_teardown(hci, ConnectionRole::Central, !host_disconnect).await?;
                roles.poll_radio(hci, true, None).map_err(handoff_error)?;
            }
            Phase::Maintenance => {
                maintenance_cycle(stack, hci, identity, control, &mut roles, ota, &mut report)
                    .await?;
            }
            _ => return Err(invalid_handoff()),
        }
    }
}

async fn maintenance_cycle<B: LinkBackend>(
    stack: &Stack<'_, HciControllerRef<'_, B>, HostPacketPool>,
    hci: &HciController<B>,
    identity: GattIdentity,
    control: &RoleControl,
    roles: &mut RoleSwitch,
    ota: &impl MaintenanceOta,
    report: &mut impl FnMut(GattReport),
) -> Result<(), GattRunError<B::Error>> {
    let exit = Cell::new(None);
    let stop = poll_fn(|cx| {
        if control.requested(cx) == RequestedRole::Maintenance {
            return Poll::Pending;
        }
        if let Poll::Ready(check) = ota.poll_exit_check(cx)
            && check.permit().is_ok()
        {
            exit.set(Some(check));
            return Poll::Ready(());
        }
        Poll::Pending
    });
    serve_maintenance(stack, hci, identity, report, ota, stop).await?;
    let approved = exit.get().ok_or_else(invalid_handoff)?;
    roles
        .request_central(approved)
        .map_err(|_| invalid_handoff())?;
    control.phase.set(roles.phase());
    // The service already disconnects any link it accepted. Only a link that
    // raced with advertising cancellation can still be present here.
    finish_teardown(hci, ConnectionRole::Peripheral, true).await?;
    let fresh = poll_fn(|cx| {
        if control.requested(cx) == RequestedRole::Maintenance {
            Poll::Ready(None)
        } else {
            ota.poll_exit_check(cx).map(Some)
        }
    })
    .await;
    if fresh.is_none_or(|check| check.permit().is_err()) {
        roles.request_maintenance();
        control.phase.set(roles.phase());
    }
    roles.poll_radio(hci, true, fresh).map_err(handoff_error)?;
    Ok(())
}

async fn finish_teardown<B: LinkBackend>(
    hci: &HciController<B>,
    role: ConnectionRole,
    retire_unclaimed: bool,
) -> Result<(), GattRunError<B::Error>> {
    poll_fn(|_| {
        if retire_unclaimed {
            match hci.retire_link_for_handoff(role) {
                Ok(()) => {}
                Err(HciError::Controller(ControllerError::Capacity)) => return Poll::Pending,
                Err(error) => return Poll::Ready(Err(radio_error(error))),
            }
        }
        match hci.radio_quiet() {
            Ok(false) => Poll::Pending,
            Ok(true) => Poll::Ready(Ok(())),
            Err(error) => Poll::Ready(Err(radio_error(error))),
        }
    })
    .await
}

fn radio_error<E>(error: HciError<E>) -> GattRunError<E> {
    GattRunError::Host(BleHostError::Controller(error))
}

fn handoff_error<E>(error: HandoffError<E>) -> GattRunError<E> {
    match error {
        HandoffError::Radio(error) => radio_error(error),
        HandoffError::Ota(_) => invalid_handoff(),
    }
}

fn invalid_handoff<E>() -> GattRunError<E> {
    GattRunError::Host(BleHostError::Controller(HciError::Controller(
        ControllerError::State,
    )))
}
