//! The existing 20-byte signed OTA transaction on a single GATT bearer.
use core::task::Poll;

use moteframe_ota::{
    Error, MaintenanceStatus, Medium,
    release::{AdmissionError, Envelope, Fragments},
};

use super::{ATT_VALUE, Session, Timing};
use crate::ab_layout::{LAYOUT_VERSION, LinkedIdentity, Slot};

/// BLE service used by the existing OTA uploader.
pub const SERVICE: [u8; 16] = 0x2f80_29e0_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
/// Write-with-response characteristic of the OTA service.
pub const VALUE: [u8; 16] = 0x2f80_29e1_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();

/// Read-only FR8029DP target reference. This is not an authenticated identity.
pub const TARGET_INFO: [u8; 16] = 0x2f80_29e2_7ff7_48b0_a64e_d6eb_c735_b251_u128.to_le_bytes();
/// Version, layout, runtime, role, running slot and confirmed release sequence.
pub const TARGET_INFO_BYTES: usize = 10;

pub(super) fn encode_target_info(slot: Slot, identity: LinkedIdentity) -> [u8; TARGET_INFO_BYTES] {
    let mut bytes = [
        1,
        0,
        0,
        identity.runtime as u8,
        identity.role as u8,
        slot as u8,
        0,
        0,
        0,
        0,
    ];
    bytes[1..3].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    bytes[6..].copy_from_slice(&identity.release.to_le_bytes());
    bytes
}

const FINISH: u8 = 3;
const OFFER: u8 = 5;
const REPLAY: u8 = 6;

/// Response to one serialized ATT Write Request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    /// Send the standard Write Response.
    Accepted,
    /// Reject malformed or unapproved input.
    Rejected,
    /// Retry after reconciling resources or a storage fault.
    Retry,
}

enum LinkPhase {
    None,
    WaitingForReply(Envelope),
    WaitingForDisconnect(Envelope),
    ReadyToVerify(Envelope),
    WaitingForFinishReply,
    WaitingForFinishDisconnect,
    ReadyToRestart,
}

/// Connection-local assembly and the retained signed download.
pub struct OtaLink<'a, M, T> {
    session: Session<'a, M, T>,
    fragments: Fragments,
    opcode: Option<u8>,
    phase: LinkPhase,
}

impl<M, T> core::fmt::Debug for OtaLink<'_, M, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OtaLink").finish_non_exhaustive()
    }
}

impl<'a, M: Medium, T: Timing> OtaLink<'a, M, T> {
    /// Own the flash session until the whole maintenance operation ends.
    #[must_use]
    pub const fn new(session: Session<'a, M, T>) -> Self {
        Self {
            session,
            fragments: Fragments::new(),
            opcode: None,
            phase: LinkPhase::None,
        }
    }

    /// Read the confirmed running image reference used for client-side package selection.
    #[must_use]
    pub const fn target_info(&self) -> [u8; TARGET_INFO_BYTES] {
        self.session.target_info()
    }

    /// Feed one authorized connection's write. Poll the same write while pending.
    /// The adapter below must separately fence the corresponding ATT reply.
    pub fn poll_write(&mut self, bytes: &[u8], permit: impl FnMut(u32) -> bool) -> Poll<Reply> {
        if bytes.len() > ATT_VALUE {
            return Poll::Ready(Reply::Rejected);
        }
        if !matches!(self.phase, LinkPhase::None) {
            return Poll::Ready(Reply::Retry);
        }
        if let [op @ (OFFER | REPLAY), fragment @ ..] = bytes {
            return Poll::Ready(self.fragment(*op, fragment));
        }
        if self.opcode.is_some() {
            self.reset_fragments();
            return Poll::Ready(Reply::Rejected);
        }
        self.session
            .poll_write(bytes, permit)
            .map(|result| match result {
                Ok(()) => {
                    // DP FINISH success requires a verified durable Pending
                    // record, even if a prior media error is still latched.
                    if bytes == [FINISH] {
                        self.phase = LinkPhase::WaitingForFinishReply;
                    }
                    Reply::Accepted
                }
                Err(Error::Media) => Reply::Retry,
                Err(Error::Invalid | Error::Pending) => Reply::Rejected,
            })
    }

    fn reset_fragments(&mut self) {
        self.fragments.reset();
        self.opcode = None;
    }

    fn fragment(&mut self, opcode: u8, fragment: &[u8]) -> Reply {
        let Some((&offset, bytes)) = fragment.split_first() else {
            self.reset_fragments();
            self.session.suspend();
            return Reply::Rejected;
        };
        if offset == 0 {
            self.reset_fragments();
            self.session.suspend();
            self.opcode = Some(opcode);
        }
        if self.opcode != Some(opcode) {
            self.reset_fragments();
            self.session.suspend();
            return Reply::Rejected;
        }
        match self.fragments.push(offset, bytes) {
            Ok(Some(proof)) => {
                self.reset_fragments();
                if opcode == OFFER {
                    self.phase = LinkPhase::WaitingForReply(proof);
                } else if self.session.admit_prepared(&proof).is_err() {
                    return Reply::Rejected;
                }
                Reply::Accepted
            }
            Ok(None) => Reply::Accepted,
            Err(_) => {
                self.reset_fragments();
                Reply::Rejected
            }
        }
    }

    /// Record the matching link-layer ACK of this write's ATT reply.
    /// Returns true when this connection should retire before verification or reset.
    pub fn reply_acknowledged(&mut self, request: &[u8], reply: Reply) -> bool {
        if reply != Reply::Accepted {
            return false;
        }
        let next = match (
            core::mem::replace(&mut self.phase, LinkPhase::None),
            request,
        ) {
            (LinkPhase::WaitingForReply(proof), [OFFER, ..]) => {
                LinkPhase::WaitingForDisconnect(proof)
            }
            (LinkPhase::WaitingForFinishReply, [FINISH]) => LinkPhase::WaitingForFinishDisconnect,
            (state, _) => {
                self.phase = state;
                return false;
            }
        };
        self.phase = next;
        true
    }

    /// Whether FINISH publication and its matching ACK survived connection retirement.
    /// The caller must also establish that the radio is idle before resetting.
    #[must_use]
    pub const fn restart_ready(&self) -> bool {
        matches!(self.phase, LinkPhase::ReadyToRestart)
    }

    /// Revoke connection admission and incomplete fragments. An unacknowledged
    /// offer is discarded. A completed download can replay its FINISH after reconnect.
    pub fn disconnected(&mut self) {
        self.reset_fragments();
        self.session.suspend();
        self.phase = match core::mem::replace(&mut self.phase, LinkPhase::None) {
            LinkPhase::WaitingForDisconnect(proof) | LinkPhase::ReadyToVerify(proof) => {
                LinkPhase::ReadyToVerify(proof)
            }
            LinkPhase::WaitingForFinishDisconnect | LinkPhase::ReadyToRestart => {
                LinkPhase::ReadyToRestart
            }
            _ => LinkPhase::None,
        };
    }

    /// Verify only after the controller confirms that no connection or radio
    /// procedure remains. Reconnecting peers must then replay the verified offer.
    ///
    /// # Errors
    /// Returns a verification error for a rejected offer.
    pub fn verify_while_idle(&mut self) -> Result<bool, AdmissionError> {
        let LinkPhase::ReadyToVerify(proof) = &self.phase else {
            return Ok(false);
        };
        let result = self.session.prepare(proof).map(|()| true);
        self.phase = LinkPhase::None;
        result
    }

    /// Whether this live session is idle enough to request role handoff.
    /// The caller must separately drain HCI/ATT and recheck the durable install.
    #[must_use]
    pub fn can_leave(&self) -> bool {
        self.status() == MaintenanceStatus::Idle
    }

    /// Sample receiver work, including a fragmented offer or link transition.
    #[must_use]
    pub fn status(&self) -> MaintenanceStatus {
        let status = self.session.status();
        if status == MaintenanceStatus::Idle
            && (self.opcode.is_some() || !matches!(self.phase, LinkPhase::None))
        {
            MaintenanceStatus::WorkPending
        } else {
            status
        }
    }

    /// Check for a retained offer or download after the caller has drained the link.
    /// Partial proofs and pending protocol transitions still own maintenance.
    #[must_use]
    pub fn waiting_for_resume(&self) -> bool {
        self.opcode.is_none()
            && matches!(self.phase, LinkPhase::None)
            && self.session.status() == MaintenanceStatus::Suspended
    }

    /// Abandon a verified offer or suspended transfer on explicit local cancellation.
    pub fn abort_suspended(&mut self) -> bool {
        matches!(self.phase, LinkPhase::None) && self.session.abort_suspended()
    }
}
