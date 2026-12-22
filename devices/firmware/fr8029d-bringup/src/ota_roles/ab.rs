//! Connect the shared GATT maintenance path to the slot-bound OTA receiver.

use super::{ExitCheck, InstallState, MaintenanceOta};
use crate::{
    boot_journal,
    boot_policy::Slot,
    gatt_runner::OtaReply,
    ota::{AbInstall, Error, Medium, Receiver},
};
use ble_host_trouble::{HostPacketPool, host::prelude::Connection};
use core::{
    cell::RefCell,
    fmt,
    task::{Context, Poll, Waker},
};
use moteframe_ota::MaintenanceStatus;
#[cfg(feature = "ota-release-auth")]
use {
    crate::ota::SignedAbReceiver,
    moteframe_ota::release::{Envelope, Fragments, Runtime},
    p256::ecdsa::VerifyingKey,
};

#[cfg(feature = "ota-release-auth")]
const PROOF_OFFER: u8 = 0x05;
#[cfg(feature = "ota-release-auth")]
const PROOF_REPLAY: u8 = 0x06;

// Include the NOR status reads in the existing 5 ms journal read budget.
const EXIT_CHECK_US: u32 = 6_000;

/// The inactive image and boot journal serviced by the same NOR owner.
pub trait AbMedium: Medium + boot_journal::Medium {
    /// Verify the controller and NOR are idle and the normal protection is set.
    ///
    /// # Errors
    /// A busy, unprotected or unreadable medium cannot authorize leaving OTA.
    fn check_idle_protection(&mut self) -> Result<(), Error>;
}

/// Product authorization and radio timing for the maintenance application.
pub trait MaintenancePolicy {
    /// Check the live connection's authorization for the current request.
    /// Called for each step of a write, including a replayed FINISH.
    fn may_write(&self, connection: &Connection<'_, HostPacketPool>, frame: &[u8]) -> bool;

    /// Reserve a window in which one synchronous Flash step can complete.
    /// Return ready true to allow the step, pending to wait and register a
    /// wake, or ready false when the current write must retry after reconnect.
    /// Check the current deadline again for every invocation.
    fn poll_flash_window(&self, budget_us: u32, cx: &mut Context<'_>) -> Poll<bool>;
}

/// A foreground A/B receiver retained across maintenance connections.
///
/// Transfer state, journal reads and protection checks use the same owner.
/// Only the foreground may operate this storage. After constructing the
/// adapter, keep direct storage access outside of an active maintenance run.
pub struct AbMaintenance<'a, M: AbMedium, P> {
    receiver: RefCell<Transfer<'a, M>>,
    storage: &'a RefCell<M>,
    running: Slot,
    policy: &'a P,
}

impl<M: AbMedium, P> fmt::Debug for AbMaintenance<'_, M, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbMaintenance")
            .field("running_slot", &self.running)
            .finish_non_exhaustive()
    }
}

impl<'a, M: AbMedium, P> AbMaintenance<'a, M, P> {
    /// Start maintenance with the running slot and preapproved image manifest.
    /// The running slot comes from the linked entry after boot confirmation.
    #[must_use]
    pub const fn new(
        storage: &'a RefCell<M>,
        running: Slot,
        trusted: [u8; 40],
        policy: &'a P,
    ) -> Self {
        Self {
            receiver: RefCell::new(Transfer::Pinned(Receiver::new_ab(
                SharedMedium(storage),
                running,
                trusted,
            ))),
            storage,
            running,
            policy,
        }
    }

    /// Accept independently signed releases for this board and runtime.
    ///
    /// A complete proof is staged until the GATT reply drains and the old
    /// link ends. The next link must replay the same proof before any OTA command.
    #[cfg(feature = "ota-release-auth")]
    #[must_use]
    pub fn new_signed(
        storage: &'a RefCell<M>,
        running: Slot,
        class: [u8; 16],
        runtime: Runtime,
        current_sequence: u32,
        key: &'a VerifyingKey,
        policy: &'a P,
    ) -> Self {
        let receiver = Receiver::new_signed_ab(
            SharedMedium(storage),
            running,
            class,
            runtime,
            current_sequence,
            key,
        );
        Self {
            receiver: RefCell::new(Transfer::Signed(SignedLink {
                receiver,
                fragments: Fragments::new(),
                pending: None,
                opcode: None,
            })),
            storage,
            running,
            policy,
        }
    }

    /// Discard a suspended, unpublished download on explicit local cancellation.
    /// Request Central through the role control to wake its exit checks.
    /// Returns false during active work, after publication or on uncertain media.
    pub fn abort_suspended(&self) -> bool {
        let Ok(mut receiver) = self.receiver.try_borrow_mut() else {
            return false;
        };
        receiver.abort_suspended()
    }
}

impl<M: AbMedium, P: MaintenancePolicy> MaintenanceOta for AbMaintenance<'_, M, P> {
    fn poll_request(
        &self,
        request: Option<(&Connection<'_, HostPacketPool>, &[u8], &Waker)>,
    ) -> Poll<OtaReply> {
        let Ok(mut receiver) = self.receiver.try_borrow_mut() else {
            return Poll::Ready(OtaReply::Retry);
        };
        let Some((connection, request, waker)) = request else {
            receiver.suspend();
            return Poll::Ready(OtaReply::Accepted);
        };
        if !self.policy.may_write(connection, request) {
            receiver.suspend();
            return Poll::Ready(OtaReply::Rejected);
        }
        #[cfg(feature = "ota-release-auth")]
        if let Transfer::Signed(signed) = &mut *receiver {
            if signed.pending.is_some() {
                return Poll::Ready(OtaReply::Retry);
            }
            if let [opcode @ (PROOF_OFFER | PROOF_REPLAY), rest @ ..] = request {
                return Poll::Ready(signed.stage(*opcode, rest));
            }
        }

        let mut cx = Context::from_waker(waker);
        let mut denied = None;
        let response = receiver.poll_receive_with_budget(request, |budget| {
            let window = self.policy.poll_flash_window(budget, &mut cx);
            if window == Poll::Ready(true) {
                return true;
            }
            denied = Some(window);
            false
        });
        if denied == Some(Poll::Ready(false)) {
            receiver.suspend();
            return Poll::Ready(OtaReply::Retry);
        }
        if response.is_pending() && denied.is_none() {
            // A bounded step yielded. Continue after the Host services the link.
            waker.wake_by_ref();
        }
        response.map(|result| {
            if result.is_ok() {
                OtaReply::Accepted
            } else {
                #[cfg(feature = "ota-write-trace")]
                trace::count(trace::Event::CommandDenied);
                OtaReply::Rejected
            }
        })
    }

    #[cfg(feature = "ota-release-auth")]
    fn disconnect_after_reply(&self) -> bool {
        matches!(self.receiver.try_borrow().as_deref(), Ok(Transfer::Signed(signed)) if signed.pending.is_some())
    }

    #[cfg(feature = "ota-release-auth")]
    fn radio_idle(&self) {
        if let Ok(mut receiver) = self.receiver.try_borrow_mut()
            && let Transfer::Signed(signed) = &mut *receiver
            && let Some(proof) = signed.pending.take()
        {
            // The next replay Write Request reports whether this proof was accepted.
            let result = signed.receiver.prepare(&proof);
            #[cfg(not(feature = "ota-admission-trace"))]
            let _ = result;
            #[cfg(feature = "ota-admission-trace")]
            trace::count(trace::prepared(result));
        }
    }

    fn poll_exit_check(&self, cx: &mut Context<'_>) -> Poll<ExitCheck> {
        let receiver = self
            .receiver
            .try_borrow()
            .map_or(MaintenanceStatus::WorkPending, |receiver| {
                receiver.maintenance_status()
            });
        let mut exit = ExitCheck {
            receiver,
            install: InstallState::Uncertain,
            // The GATT runner fences the ATT reply before polling the stop.
            att_reply_pending: false,
        };
        if receiver != MaintenanceStatus::Idle {
            return Poll::Ready(exit);
        }
        if !core::task::ready!(self.policy.poll_flash_window(EXIT_CHECK_US, cx)) {
            return Poll::Ready(exit);
        }
        if let Ok(mut storage) = self.storage.try_borrow_mut()
            && storage.check_idle_protection().is_ok()
        {
            let state = boot_journal::load(&mut *storage)
                .ok()
                .flatten()
                .map(|record| record.state);
            exit.install = InstallState::from_readback(state, self.running, true);
        }
        Poll::Ready(exit)
    }
}

#[cfg_attr(
    feature = "ota-release-auth",
    allow(
        clippy::large_enum_variant,
        reason = "Own one receiver and its bounded proof buffers without a heap"
    )
)]
enum Transfer<'a, M: AbMedium> {
    Pinned(Receiver<SharedMedium<'a, M>, AbInstall>),
    #[cfg(feature = "ota-release-auth")]
    Signed(SignedLink<'a, M>),
}

impl<M: AbMedium> Transfer<'_, M> {
    fn maintenance_status(&self) -> MaintenanceStatus {
        match self {
            Self::Pinned(receiver) => receiver.maintenance_status(),
            #[cfg(feature = "ota-release-auth")]
            Self::Signed(signed) if signed.pending.is_some() => MaintenanceStatus::WorkPending,
            #[cfg(feature = "ota-release-auth")]
            Self::Signed(signed) => signed.receiver.maintenance_status(),
        }
    }

    fn suspend(&mut self) {
        match self {
            Self::Pinned(receiver) => receiver.suspend(),
            #[cfg(feature = "ota-release-auth")]
            Self::Signed(signed) => {
                signed.reset_fragments();
                signed.receiver.suspend();
            }
        }
    }

    fn abort_suspended(&mut self) -> bool {
        if self.maintenance_status() != MaintenanceStatus::Suspended {
            return false;
        }
        match self {
            Self::Pinned(receiver) => {
                receiver.abort();
                true
            }
            #[cfg(feature = "ota-release-auth")]
            Self::Signed(signed) => {
                signed.reset_fragments();
                signed.receiver.abort_suspended()
            }
        }
    }

    fn poll_receive_with_budget(
        &mut self,
        frame: &[u8],
        permit: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        match self {
            Self::Pinned(receiver) => receiver.poll_receive_with_budget(frame, permit),
            #[cfg(feature = "ota-release-auth")]
            Self::Signed(signed) => signed.receiver.poll_receive_with_budget(frame, permit),
        }
    }
}

#[cfg(feature = "ota-release-auth")]
struct SignedLink<'a, M: AbMedium> {
    receiver: SignedAbReceiver<'a, SharedMedium<'a, M>>,
    fragments: Fragments,
    pending: Option<Envelope>,
    opcode: Option<u8>,
}

#[cfg(feature = "ota-release-auth")]
impl<M: AbMedium> SignedLink<'_, M> {
    fn reset_fragments(&mut self) {
        self.fragments.reset();
        self.opcode = None;
    }

    fn stage(&mut self, opcode: u8, fragment: &[u8]) -> OtaReply {
        let Some((&offset, bytes)) = fragment.split_first() else {
            self.reset_fragments();
            self.receiver.suspend();
            return OtaReply::Rejected;
        };
        if offset == 0 {
            self.reset_fragments();
            self.receiver.suspend();
            self.opcode = Some(opcode);
        }
        if self.opcode != Some(opcode) {
            self.reset_fragments();
            self.receiver.suspend();
            return OtaReply::Rejected;
        }
        match self.fragments.push(offset, bytes) {
            Ok(Some(proof)) => {
                self.opcode = None;
                if opcode == PROOF_OFFER {
                    self.pending = Some(proof);
                    OtaReply::Accepted
                } else if self.receiver.admit_prepared(&proof).is_ok() {
                    #[cfg(feature = "ota-admission-trace")]
                    trace::count(trace::Event::ReplayAccepted);
                    OtaReply::Accepted
                } else {
                    #[cfg(feature = "ota-admission-trace")]
                    trace::count(trace::Event::ReplayDenied);
                    OtaReply::Rejected
                }
            }
            Ok(None) => OtaReply::Accepted,
            Err(_) => {
                self.reset_fragments();
                OtaReply::Rejected
            }
        }
    }
}

// A loan never outlives the synchronous call to the underlying medium.
struct SharedMedium<'a, M>(&'a RefCell<M>);

impl<M: Medium> Medium for SharedMedium<'_, M> {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .read(offset, bytes)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        #[cfg(feature = "ota-write-trace")]
        trace::count(trace::Event::SlotErase);
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .erase(offset)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        #[cfg(feature = "ota-write-trace")]
        trace::count(trace::Event::SlotProgram);
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .program(offset, bytes)
    }
}

impl<M: boot_journal::Medium> boot_journal::Medium for SharedMedium<'_, M> {
    type Error = Error;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .read(offset, bytes)
            .map_err(|_| Error::Media)
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        #[cfg(feature = "ota-write-trace")]
        trace::count(trace::Event::JournalErase);
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .erase(offset)
            .map_err(|_| Error::Media)
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        #[cfg(feature = "ota-write-trace")]
        trace::count(trace::Event::JournalProgram);
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::Media)?
            .program(offset, bytes)
            .map_err(|_| Error::Media)
    }
}

// Per-boot SWD counters. Count attempted mutations before borrowing NOR,
// including failed calls. Neither production policy nor control flow reads them.
#[cfg(feature = "ota-write-trace")]
mod trace {
    use core::sync::atomic::{AtomicU32, Ordering};
    #[cfg(feature = "ota-admission-trace")]
    use moteframe_ota::release::AdmissionError;

    #[derive(Debug, PartialEq, Eq)]
    #[repr(usize)]
    pub(super) enum Event {
        SlotErase,
        SlotProgram,
        JournalErase,
        JournalProgram,
        #[cfg(feature = "ota-admission-trace")]
        Prepared,
        #[cfg(feature = "ota-admission-trace")]
        Signature,
        #[cfg(feature = "ota-admission-trace")]
        Sequence,
        #[cfg(feature = "ota-admission-trace")]
        Target,
        #[cfg(feature = "ota-admission-trace")]
        Other,
        #[cfg(feature = "ota-admission-trace")]
        ReplayAccepted,
        #[cfg(feature = "ota-admission-trace")]
        ReplayDenied,
        // Keep the SWD layout identical without the seven signed-only counters.
        CommandDenied = 11,
    }

    const WORDS: usize = Event::CommandDenied as usize + 1;
    // SAFETY: This unique ARM symbol exports only diagnostic counters to SWD.
    #[cfg_attr(target_arch = "arm", allow(unsafe_code), unsafe(no_mangle))]
    static FR29_OTA_ADMISSION: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];

    pub(super) fn count(event: Event) {
        FR29_OTA_ADMISSION[event as usize].fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "ota-admission-trace")]
    pub(super) fn prepared(result: Result<(), AdmissionError>) -> Event {
        match result {
            Ok(()) => Event::Prepared,
            Err(AdmissionError::Signature) => Event::Signature,
            Err(AdmissionError::Sequence) => Event::Sequence,
            Err(AdmissionError::Target) => Event::Target,
            Err(_) => Event::Other,
        }
    }
}

#[cfg(all(test, feature = "ota-admission-trace"))]
#[test]
fn admission_counters_distinguish_policy_failures_from_bad_signatures() {
    use moteframe_ota::release::AdmissionError;
    use trace::Event;
    assert_eq!(
        trace::prepared(Err(AdmissionError::Sequence)),
        Event::Sequence
    );
    assert_eq!(trace::prepared(Err(AdmissionError::Target)), Event::Target);
    assert_eq!(
        trace::prepared(Err(AdmissionError::Signature)),
        Event::Signature
    );
    assert_eq!(trace::prepared(Err(AdmissionError::Format)), Event::Other);
    assert_eq!(trace::prepared(Ok(())), Event::Prepared);
}

#[cfg(all(test, feature = "ota-write-trace"))]
#[test]
fn write_trace_preserves_the_swd_counter_layout() {
    use trace::Event;
    assert_eq!(Event::SlotErase as usize, 0);
    assert_eq!(Event::SlotProgram as usize, 1);
    assert_eq!(Event::JournalErase as usize, 2);
    assert_eq!(Event::JournalProgram as usize, 3);
    assert_eq!(Event::CommandDenied as usize, 11);
    #[cfg(feature = "ota-admission-trace")]
    assert_eq!(Event::ReplayDenied as usize, 10);
}
