//! Dedicated encrypted App authentication and OTA services for a maintenance connection.
//! The board supplies the service UUIDs, per-device authentication, upgrade policy,
//! flash timing and a receiver pinned to its approved FR8026D image and layout.

use ble_host_trouble::host::{
    att::{AttClient, AttReq, AttRsp},
    prelude::{
        AttErrorCode, AttributeTable, Characteristic, CharacteristicProp, Error, GattConnection,
        GattConnectionEvent, GattEvent, PacketPool, PermissionLevel, Service,
    },
};
use core::{
    fmt,
    future::poll_fn,
    task::{Poll, Waker},
};
use embassy_sync::blocking_mutex::raw::RawMutex;
use fr8026d_chip::qspi::ota::{
    BoardPolicy, Error as OtaError, Geometry, Medium, Receiver, Staging,
};
use moteframe_wearable_protocol::{Authenticator, Frame, Session, Status};

/// Board-assigned 128-bit UUIDs in Bluetooth little-endian byte order.
#[derive(Clone, Copy)]
pub struct Uuids {
    /// Service containing the App authentication characteristics.
    pub app_service: [u8; 16],
    /// App control Write Request characteristic.
    pub control_write: [u8; 16],
    /// Device control reply Notify characteristic and its CCCD.
    pub control_notify: [u8; 16],
    /// Dedicated firmware update service.
    pub ota_service: [u8; 16],
    /// BEGIN, DATA, RESUME and FINISH Write Request characteristic.
    pub ota_write: [u8; 16],
}

impl fmt::Debug for Uuids {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Uuids").finish_non_exhaustive()
    }
}

/// Board timing relative to the live BLE connection and radio scheduler.
pub trait WorkWindow {
    /// Monotonic milliseconds used to expire a pending App authentication challenge.
    fn now_ms(&self) -> u64;
    /// Register or replace the wakeup before checking time availability. Wake the
    /// task on each new work window and on disconnection, including after a
    /// permitted step that deliberately yielded, such as a hash readback page.
    fn register(&mut self, waker: &Waker);
    /// Reserve the requested worst-case duration, in microseconds, before the
    /// next radio deadline. A declined reservation performs no flash operation.
    fn reserve(&mut self, microseconds: u32) -> bool;
}

/// Outcome of one physical maintenance connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// Serve the next peer; the approved image and verified checkpoints remain available.
    Disconnected,
    /// FINISH and ACTIVATE were accepted, then the authorized central closed the link.
    /// The caller may now perform its product-specific reset to the supervisor.
    Activate,
}

/// ATT handles for the two registered maintenance services.
pub struct Profile {
    control: u16,
    notify: Characteristic<[u8]>,
    ota: u16,
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Profile").finish_non_exhaustive()
    }
}

impl Profile {
    /// Attribute slots added by this profile, including characteristic declarations and CCCD.
    pub const ATTRIBUTES: usize = 9;

    /// Add the authentication and OTA services to an attribute table. Only
    /// encrypted Write Requests are declared, and the control CCCD requires encryption.
    ///
    /// # Errors
    /// Rejects insufficient table space or duplicate, zero or erased UUIDs before registering any attribute.
    pub fn register<M: RawMutex, const N: usize>(
        table: &mut AttributeTable<'_, M, N>,
        ids: Uuids,
    ) -> Result<Self, Error> {
        if N - table.len() < Self::ATTRIBUTES {
            return Err(Error::InsufficientSpace);
        }
        let values = [
            ids.app_service,
            ids.control_write,
            ids.control_notify,
            ids.ota_service,
            ids.ota_write,
        ];
        if values
            .iter()
            .enumerate()
            .any(|(i, id)| *id == [0; 16] || *id == [0xff; 16] || values[..i].contains(id))
        {
            return Err(Error::InvalidValue);
        }
        let secure = PermissionLevel::EncryptionRequired;
        let mut app = table.add_service(Service::new(ids.app_service));
        let control = app
            .add_characteristic_small(ids.control_write, [CharacteristicProp::Write], 0u8)
            .write_permission(secure)
            .build()
            .handle;
        let notify = app
            .add_characteristic_small(ids.control_notify, [CharacteristicProp::Notify], 0u8)
            .cccd_permission(secure)
            .build()
            .to_raw();
        app.build();
        let mut service = table.add_service(Service::new(ids.ota_service));
        let ota = service
            .add_characteristic_small(ids.ota_write, [CharacteristicProp::Write], 0u8)
            .write_permission(secure)
            .build()
            .handle;
        service.build();
        Ok(Self {
            control,
            notify,
            ota,
        })
    }

    /// Serve the maintenance profile for exactly one physical connection.
    /// The caller runs the BLE host/controller and configures its SMP security
    /// and pairing policy. Use a table dedicated to GAP and the update services.
    /// Authentication uses the supplied per-device backend. The grant callback
    /// must consult current board policy for the *verified* installation ID.
    /// The board handles non-GATT events through `link_event`, including pairing,
    /// OOB and parameter-change requests. Use 4096-byte checkpoints. RETRY=15
    /// allows 20-byte writes, RETRY=239 accepts the full 244-byte value. RETRY=0
    /// requires a radio window large enough for each entire admitted write.
    /// Serve successive peers with the same receiver to permit checkpoint resume.
    /// After a successful FINISH reply, the authenticated central may send the
    /// FR26 ACTIVATE value [5], wait for its Write Response and disconnect with
    /// HCI reason 0x13. The result authorizes an explicit board reset. A timeout,
    /// failed pairing or cancelled future discards activation and link credentials.
    /// The peer may authenticate again and repeat FINISH against the durable journal.
    /// Each write has a 24-second work budget. A FINISH that verified pages may
    /// return Procedure Already In Progress; repeat it on the same link. No work
    /// window returns Insufficient Resources. Both preserve the receiver cursor.
    ///
    /// # Errors
    /// Propagates host reply or notification errors. Close a failed connection before reuse.
    pub async fn serve<
        'stack,
        'server,
        P: PacketPool,
        M: Medium,
        B: BoardPolicy,
        const RETRY: usize,
    >(
        &self,
        conn: &GattConnection<'stack, 'server, P>,
        receiver: &mut Receiver<M, Staging<B>, 256, RETRY>,
        auth: &mut impl Authenticator,
        mut granted: impl FnMut(&[u8; 16]) -> bool,
        window: &mut impl WorkWindow,
        mut link_event: impl AsyncFnMut(GattConnectionEvent<'stack, 'server, P>) -> Result<(), Error>,
    ) -> Result<SessionEnd, Error> {
        if B::Geometry::CHECKPOINT_BYTES != 4096 || (RETRY != 0 && RETRY < 15) {
            return Err(Error::InvalidValue);
        }
        let mut transfer = Transfer::new(receiver);
        loop {
            let event = conn.next().await;
            let refresh = |transfer: &mut Transfer<'_, M, B, RETRY>| {
                transfer.update(
                    conn.raw()
                        .security_level()
                        .is_ok_and(|level| level.encrypted()),
                    self.notify.should_notify(conn),
                    conn.raw().att_mtu(),
                );
            };
            if let GattConnectionEvent::Disconnected { reason } = event {
                return Ok(transfer.disconnected(reason.into_inner(), &mut granted));
            }
            refresh(&mut transfer);
            let write = match event {
                GattConnectionEvent::Gatt { event }
                    if matches!(
                        event.payload().incoming(),
                        AttClient::Request(
                            AttReq::PrepareWrite { .. } | AttReq::ExecuteWrite { .. }
                        )
                    ) =>
                {
                    event
                        .reject(AttErrorCode::REQUEST_NOT_SUPPORTED)?
                        .send()
                        .await;
                    continue;
                }
                GattConnectionEvent::Gatt {
                    event: GattEvent::Write(write),
                } => write,
                GattConnectionEvent::Gatt { event } => {
                    event.accept()?.send().await;
                    continue;
                }
                event => {
                    transfer.forward(event, &mut link_event).await?;
                    continue;
                }
            };
            let AttClient::Request(AttReq::Write { handle, data }) = write.payload().incoming()
            else {
                // Commands have no response. Prevent WriteEvent's automatic acceptance.
                drop(write.into_payload());
                continue;
            };
            if !transfer.encrypted {
                write
                    .reject(AttErrorCode::INSUFFICIENT_ENCRYPTION)?
                    .send()
                    .await;
            } else if Some(handle) == self.notify.cccd_handle {
                let valid = matches!(data, [0 | 1, 0]);
                if valid && data == [0, 0] {
                    transfer.update(true, false, conn.raw().att_mtu());
                }
                if valid {
                    write.accept()
                } else {
                    write.reject(AttErrorCode::VALUE_NOT_ALLOWED)
                }?
                .send()
                .await;
            } else if handle == self.control {
                if !transfer.subscribed {
                    write
                        .reject(AttErrorCode::CCCD_IMPROPERLY_CONFIGURED)?
                        .send()
                        .await;
                    continue;
                }
                let reply = transfer.control(window.now_ms(), data, auth);
                write.accept_unprocessed()?.send().await;
                refresh(&mut transfer);
                if transfer.encrypted
                    && transfer.subscribed
                    && let Some(frame) = reply
                {
                    self.notify
                        .notify_raw(conn, frame.as_bytes(), false)
                        .await?;
                }
            } else if handle == self.ota {
                // A pending flash poll may be cancelled. Strip WriteEvent's
                // auto-accept guard before yielding so no success can escape.
                let request = write.into_payload();
                let AttClient::Request(AttReq::Write { data, .. }) = request.incoming() else {
                    return Err(Error::InvalidValue);
                };
                let opcode = data.first().copied();
                let mut budget = WriteBudget::new(window.now_ms());
                let done = poll_fn(|cx| {
                    window.register(cx.waker());
                    if !conn.raw().is_connected() {
                        return Poll::Ready(None);
                    }
                    refresh(&mut transfer);
                    let now = window.now_ms();
                    transfer
                        .poll_window(
                            data,
                            &mut granted,
                            |us| window.reserve(us),
                            now,
                            &mut budget,
                        )
                        .map(Some)
                })
                .await;
                let Some(result) = done else {
                    return Ok(SessionEnd::Disconnected);
                };
                let response = match result {
                    Ok(()) => AttRsp::Write,
                    Err(code) => AttRsp::Error {
                        request: 0x12,
                        handle,
                        code,
                    },
                };
                request.reply(response).await?;
                if result.is_ok()
                    && let Some(opcode) = opcode
                {
                    transfer.acknowledged(opcode);
                }
            } else {
                write
                    .reject(AttErrorCode::WRITE_NOT_PERMITTED)?
                    .send()
                    .await;
            }
        }
    }
}

// Leave six seconds for scheduling and transmitting the ATT response.
struct WriteBudget {
    started: u64,
    progressed: bool,
}

impl WriteBudget {
    fn new(started: u64) -> Self {
        Self {
            started,
            progressed: false,
        }
    }
}

// This guard borrows the receiver for the entire physical connection. A new
// connection constructs a fresh Session, while the receiver retains its checkpoint.
struct Transfer<'a, M: Medium, B: BoardPolicy, const R: usize> {
    receiver: &'a mut Receiver<M, Staging<B>, 256, R>,
    session: Session,
    finished: bool,
    activate: bool,
    limit: u16,
    encrypted: bool,
    subscribed: bool,
}

impl<'a, M: Medium, B: BoardPolicy, const R: usize> Transfer<'a, M, B, R> {
    fn new(receiver: &'a mut Receiver<M, Staging<B>, 256, R>) -> Self {
        receiver.suspend();
        Self {
            receiver,
            session: Session::new(),
            finished: false,
            activate: false,
            limit: 0,
            encrypted: false,
            subscribed: false,
        }
    }

    fn update(&mut self, encrypted: bool, subscribed: bool, mtu: u16) {
        self.encrypted = encrypted;
        self.subscribed = subscribed;
        let local = if R == 0 {
            244
        } else {
            R.saturating_add(5).min(244) as u16
        };
        self.limit = mtu.saturating_sub(3).min(local);
        self.session
            .set_link(encrypted && self.limit >= 20, subscribed);
        if !encrypted || !subscribed || self.limit < 20 {
            self.clear_activation();
            self.receiver.suspend();
        }
    }

    fn control(&mut self, now: u64, value: &[u8], auth: &mut impl Authenticator) -> Option<Frame> {
        if self.session.installation().is_some()
            && matches!(Frame::decode(value), Some((0, 1 | 2, _)))
        {
            self.clear_activation();
            self.receiver.suspend();
        }
        self.session
            .control(now, value, auth, |_, _, _, _, _| Err(Status::Unsupported))
    }

    fn clear_activation(&mut self) {
        self.finished = false;
        self.activate = false;
    }

    fn acknowledged(&mut self, opcode: u8) {
        match opcode {
            3 => {
                self.finished = true;
                self.activate = false;
            }
            5 => self.activate = self.finished,
            _ => self.clear_activation(),
        }
    }

    fn disconnected(&self, reason: u8, granted: impl FnOnce(&[u8; 16]) -> bool) -> SessionEnd {
        if reason == 0x13 && self.activate && self.session.installation().is_some_and(granted) {
            SessionEnd::Activate
        } else {
            SessionEnd::Disconnected
        }
    }

    async fn forward<'stack, 'server, P: PacketPool>(
        &mut self,
        event: GattConnectionEvent<'stack, 'server, P>,
        callback: &mut impl AsyncFnMut(GattConnectionEvent<'stack, 'server, P>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if matches!(
            event,
            GattConnectionEvent::BondLost | GattConnectionEvent::PairingFailed(_)
        ) {
            self.update(false, false, 0);
        }
        callback(event).await
    }

    fn poll_window(
        &mut self,
        value: &[u8],
        granted: impl FnOnce(&[u8; 16]) -> bool,
        mut reserve: impl FnMut(u32) -> bool,
        now: u64,
        budget: &mut WriteBudget,
    ) -> Poll<Result<(), AttErrorCode>> {
        let remaining = 24_000u64.saturating_sub(now.saturating_sub(budget.started));
        let result = self.poll(value, granted, |us| {
            let allowed = remaining > 0 && u64::from(us) <= remaining * 1000 && reserve(us);
            budget.progressed |= allowed;
            allowed
        });
        if remaining == 0 && result.is_pending() {
            let error = if value == [3] && budget.progressed {
                AttErrorCode::PROCEDURE_ALREADY_IN_PROGRESS
            } else {
                AttErrorCode::INSUFFICIENT_RESOURCES
            };
            return Poll::Ready(Err(error));
        }
        result
    }

    fn poll(
        &mut self,
        data: &[u8],
        granted: impl FnOnce(&[u8; 16]) -> bool,
        permit: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), AttErrorCode>> {
        if !self.encrypted {
            return Poll::Ready(Err(AttErrorCode::INSUFFICIENT_ENCRYPTION));
        }
        if !self.subscribed {
            return Poll::Ready(Err(AttErrorCode::CCCD_IMPROPERLY_CONFIGURED));
        }
        if data == [5] {
            if !self.session.installation().is_some_and(granted) {
                self.clear_activation();
                return Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION));
            }
            return Poll::Ready(if self.finished {
                Ok(())
            } else {
                Err(AttErrorCode::VALUE_NOT_ALLOWED)
            });
        }
        // Any further transfer command requires a fresh FINISH/ACTIVATE exchange.
        self.clear_activation();
        match self.session.authorize_ota(data, self.limit, granted) {
            Ok(_) => self
                .receiver
                .poll_receive_with_budget(data, permit)
                .map_err(|e| match e {
                    OtaError::Invalid => AttErrorCode::VALUE_NOT_ALLOWED,
                    OtaError::Pending => AttErrorCode::INSUFFICIENT_RESOURCES,
                    OtaError::Media => AttErrorCode::UNLIKELY_ERROR,
                }),
            Err(Status::Unauthenticated | Status::Forbidden) => {
                self.receiver.suspend();
                Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
            }
            Err(_) => Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED)),
        }
    }
}

impl<M: Medium, B: BoardPolicy, const R: usize> Drop for Transfer<'_, M, B, R> {
    fn drop(&mut self) {
        self.session.disconnect();
        self.receiver.suspend();
    }
}

#[cfg(test)]
mod tests;
