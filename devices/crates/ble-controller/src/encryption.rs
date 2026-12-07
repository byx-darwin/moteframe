//! Peripheral encryption start and refresh, Core Vol 6, Part B, §5.1.3.
use super::{Controller, ControllerError, ControllerEvent, Inflight, RunState};
use crate::{
    EncryptionObservation, EncryptionTransition, FrameKind, LinkBackend, LinkFrame, TxAdmission,
};
use aes::{
    Aes128Enc,
    cipher::{BlockCipherEncrypt, KeyInit},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Clear,
    Respond,
    AwaitKey,
    StartReceive,
    AwaitPeer,
    StartTransmit,
    AwaitFinalAck(u32),
    Encrypted,
    Reject,
    AwaitRejectAck(u32),
    PauseReceive,
    AwaitPauseResponse,
    AwaitRefreshRequest,
}

pub(super) struct Encryption {
    phase: Phase,
    started: u32,
    refresh: bool,
    reference: [u8; 10],
    diversifier: [u8; 16],
    iv: [u8; 8],
}
impl core::fmt::Debug for Encryption {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Encryption")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}
impl Encryption {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Clear,
            started: 0,
            refresh: false,
            reference: [0; 10],
            diversifier: [0; 16],
            iv: [0; 8],
        }
    }
    pub const fn active(&self) -> bool {
        !matches!(self.phase, Phase::Clear)
    }
    pub const fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Clear | Phase::Encrypted)
    }
    fn expired(&self, now: Option<u32>) -> bool {
        now.is_none_or(|now| (now.wrapping_sub(self.started) & 0x0fff_ffff) >= 128_000)
    }
}

impl<B: LinkBackend> Controller<B> {
    pub(crate) fn supports_encryption(&self) -> bool {
        self.backend.supports_encryption() && self.backend.data_length_clock().is_some()
    }

    /// An access error from an HCI command can occur outside the service loop.
    pub(super) fn cipher_access_failure(
        &mut self,
        failure: ControllerError<B::Error>,
    ) -> ControllerError<B::Error> {
        self.state = RunState::Faulted;
        self.encryption = Encryption::new();
        // Stop once even for a partial hardware failure. Keep the original fault
        // visible and require a full reset regardless of the cleanup result.
        let _ = self.backend.stop();
        failure
    }
    pub(crate) fn random_bytes(&mut self, out: &mut [u8]) -> Result<(), ControllerError<B::Error>> {
        match self.backend.fill_random(out) {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.cipher_access_failure(ControllerError::Protocol)),
            Err(error) => Err(self.cipher_access_failure(ControllerError::Backend(error))),
        }
    }
    pub(crate) fn provide_ltk(
        &mut self,
        ltk: Option<&[u8; 16]>,
    ) -> Result<(), ControllerError<B::Error>> {
        if self.encryption.phase != Phase::AwaitKey {
            return Err(ControllerError::State);
        }
        if self.encryption.expired(self.backend.data_length_clock()) {
            self.end(0x22)?;
            return Err(ControllerError::State);
        }
        let Some(ltk) = ltk else {
            self.encryption.phase = Phase::Reject;
            return Ok(());
        };
        // AES operates on canonical order, HCI and radio key records on LE octets.
        let mut key = Zeroizing::new(*ltk);
        key.reverse();
        let aes = Aes128Enc::new((&*key).into());
        let mut session = Zeroizing::new(self.encryption.diversifier);
        session.reverse();
        aes.encrypt_block((&mut *session).into());
        session.reverse();
        match self
            .backend
            .install_session_key(&session, &self.encryption.iv)
        {
            Ok(true) => {
                self.encryption.phase = Phase::StartReceive;
                Ok(())
            }
            Ok(false) => Err(self.cipher_access_failure(ControllerError::Protocol)),
            Err(error) => Err(self.cipher_access_failure(ControllerError::Backend(error))),
        }
    }

    fn begin_cipher(&mut self, request: &[u8]) -> Result<(), ControllerError<B::Error>> {
        self.backend
            .encryption_observed(EncryptionObservation::Request);
        let mut local = [0; 12];
        self.random_bytes(&mut local)?;
        let enc = &mut self.encryption;
        enc.started = self
            .backend
            .data_length_clock()
            .ok_or(ControllerError::State)?;
        enc.reference.copy_from_slice(&request[1..11]);
        enc.diversifier[..8].copy_from_slice(&request[11..19]);
        enc.diversifier[8..].copy_from_slice(&local[..8]);
        enc.iv[..4].copy_from_slice(&request[19..23]);
        enc.iv[4..].copy_from_slice(&local[8..]);
        enc.phase = Phase::Respond;
        Ok(())
    }

    pub(super) fn receive_encryption(
        &mut self,
        frame: &LinkFrame,
        authenticated: bool,
    ) -> Result<bool, ControllerError<B::Error>> {
        #[cfg(feature = "central")]
        if self.central_link() {
            // This profile has no Central encryption procedure or authenticated RX.
            return if authenticated {
                Err(ControllerError::Protocol)
            } else {
                Ok(false)
            };
        }
        let phase = self.encryption.phase;
        if self.encryption.busy() && self.encryption.expired(self.backend.data_length_clock()) {
            self.end(0x22)?;
            return Ok(true);
        }
        if frame.kind() == FrameKind::Continuation && frame.payload().is_empty() {
            return Ok(true);
        }
        let ctrl = (frame.kind() == FrameKind::Control).then(|| frame.payload());
        // A clear terminate is permitted before enabling RX and during a pause.
        let protected_rx = matches!(
            phase,
            Phase::Encrypted
                | Phase::StartTransmit
                | Phase::AwaitFinalAck(_)
                | Phase::PauseReceive
                | Phase::AwaitPeer
        );
        if authenticated != protected_rx {
            self.end(0x3d)?;
            return Ok(true);
        }
        if let Some([2, reason]) = ctrl {
            self.end(*reason)?;
            return Ok(true);
        }
        match (phase, ctrl) {
            (Phase::Clear | Phase::AwaitRefreshRequest, Some(request @ [3, ..]))
                if self.supports_encryption() && request.len() == 23 =>
            {
                self.begin_cipher(request)?;
            }
            (Phase::AwaitPeer, Some([6])) => {
                self.backend
                    .encryption_observed(EncryptionObservation::PeerVerified);
                self.encryption.phase = Phase::StartTransmit;
            }
            (Phase::Encrypted, Some([0x0a])) => {
                self.encryption.started = self
                    .backend
                    .data_length_clock()
                    .ok_or(ControllerError::State)?;
                self.encryption.refresh = true;
                self.encryption.phase = Phase::PauseReceive;
            }
            (Phase::AwaitPauseResponse, Some([0x0b])) => {
                self.encryption.phase = Phase::AwaitRefreshRequest;
            }
            // An unrecognized response to a previous LL control can cross ENC_RSP.
            (Phase::AwaitKey | Phase::StartReceive, Some([7, _])) => {}
            (Phase::Clear, Some([3..=6 | 0x0a..=0x0b, ..])) if self.supports_encryption() => {
                self.end(0x3d)?;
            }
            (Phase::Encrypted, Some([3..=6 | 0x0b, ..])) => self.end(0x3d)?,
            (Phase::Clear | Phase::Encrypted, _) => return Ok(false),
            _ => self.end(0x3d)?,
        }
        Ok(true)
    }

    pub(super) fn encryption_ack(&mut self, token: u32) -> Result<(), ControllerError<B::Error>> {
        if self.encryption.busy() && self.encryption.expired(self.backend.data_length_clock()) {
            return self.end(0x22);
        }
        match self.encryption.phase {
            Phase::AwaitFinalAck(expected) if token == expected => {
                self.backend
                    .encryption_observed(EncryptionObservation::FinalAck);
                self.encryption.phase = Phase::Encrypted;
                let id = self.connection.ok_or(ControllerError::State)?;
                self.emit(ControllerEvent::EncryptionEnabled {
                    id,
                    refresh: self.encryption.refresh,
                })?;
            }
            Phase::AwaitRejectAck(expected) if token == expected => {
                if self.encryption.refresh {
                    return self.end(0x06);
                }
                self.encryption = Encryption::new();
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn drive_encryption(&mut self) -> Result<(), ControllerError<B::Error>> {
        let enc = &self.encryption;
        if enc.expired(self.backend.data_length_clock()) {
            return self.end(0x22);
        }
        if self.inflight.is_some() || self.normal_events_full() {
            return Ok(());
        }
        let phase = enc.phase;
        let mut response = [4; 13];
        let (payload, transition): (&[u8], _) = match phase {
            Phase::Respond => {
                response[1..9].copy_from_slice(&enc.diversifier[8..]);
                response[9..].copy_from_slice(&enc.iv[4..]);
                (
                    &response,
                    enc.refresh.then_some(EncryptionTransition::PauseTransmit),
                )
            }
            Phase::StartReceive => (&[5], Some(EncryptionTransition::StartReceive)),
            Phase::StartTransmit => (&[6], Some(EncryptionTransition::StartTransmit)),
            Phase::PauseReceive => (&[0x0b], Some(EncryptionTransition::PauseReceive)),
            Phase::Reject if enc.refresh => (&[2, 6], None),
            Phase::Reject => (&[0x0d, 6], None),
            _ => return Ok(()),
        };
        let token = self.token.checked_add(1).ok_or(ControllerError::Capacity)?;
        let frame =
            LinkFrame::new(FrameKind::Control, payload).map_err(|_| ControllerError::Protocol)?;
        let admission = if let Some(direction) = transition {
            self.backend
                .transmit_encryption_control(token, frame, direction)
        } else {
            self.backend.transmit(token, frame)
        }
        .map_err(|error| self.cipher_access_failure(ControllerError::Backend(error)))?;
        if admission == TxAdmission::Busy {
            return Ok(());
        }
        self.token = token;
        self.inflight = Some(Inflight {
            token,
            host: false,
            terminate: false,
        });
        self.encryption.phase = match phase {
            Phase::Respond if self.ltk_masked => Phase::Reject,
            Phase::Respond => {
                let id = self.connection.ok_or(ControllerError::State)?;
                self.emit(ControllerEvent::LongTermKeyRequest {
                    id,
                    reference: crate::LongTermKeyReference(self.encryption.reference),
                })?;
                Phase::AwaitKey
            }
            Phase::StartReceive => Phase::AwaitPeer,
            Phase::StartTransmit => Phase::AwaitFinalAck(token),
            Phase::PauseReceive => Phase::AwaitPauseResponse,
            Phase::Reject => Phase::AwaitRejectAck(token),
            _ => return Err(ControllerError::Protocol),
        };
        Ok(())
    }
}
