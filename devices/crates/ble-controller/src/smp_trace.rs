//! Metadata-only tracking of SMP commands crossing the single LE ACL link.
use crate::FrameKind;

/// Complete L2CAP SMP command metadata. Key material and command bodies are never retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmpCommand {
    /// SMP command code.
    pub opcode: u8,
    /// Declared L2CAP payload length including the command code.
    pub length: u16,
    /// Pairing Failed reason for a two-byte 0x05 command, zero otherwise.
    pub failure: u8,
}

/// Observations at the Link Layer data boundary, after complete fragment admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmpObservation {
    /// The controller staged the received command for delivery to the Host.
    Received(SmpCommand),
    /// The radio admitted the final outgoing fragment of this command.
    Transmitted(SmpCommand),
    /// The controller stopped the link with this HCI reason.
    Disconnected(u8),
}

#[derive(Debug, Default)]
pub(crate) struct Fragments {
    length: u16,
    remaining: u16,
    opcode: u8,
    failure: u8,
}
impl Fragments {
    pub const EMPTY: Self = Self {
        length: 0,
        remaining: 0,
        opcode: 0,
        failure: 0,
    };

    pub fn observe(&mut self, kind: FrameKind, bytes: &[u8]) -> Option<SmpCommand> {
        let payload = match kind {
            FrameKind::Control => return None,
            FrameKind::Continuation => bytes,
            FrameKind::Start => {
                *self = Self::EMPTY;
                let [lo, hi, 6, 0, rest @ ..] = bytes else {
                    return None;
                };
                self.length = u16::from_le_bytes([*lo, *hi]);
                self.remaining = self.length;
                rest
            }
        };
        if self.remaining == 0 || payload.is_empty() {
            return None;
        }
        let count = u16::try_from(payload.len()).ok()?;
        let Some(remaining) = self.remaining.checked_sub(count) else {
            *self = Self::EMPTY;
            return None;
        };
        let offset = self.length - self.remaining;
        if offset == 0 {
            self.opcode = payload[0];
        }
        if self.opcode == 5 && self.length == 2 && remaining == 0 {
            self.failure = *payload.last()?;
        }
        self.remaining = remaining;
        (remaining == 0).then_some(SmpCommand {
            opcode: self.opcode,
            length: self.length,
            failure: self.failure,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_metadata_survives_every_fragment_boundary_without_exposing_key_material() {
        let mut pdu = [0xc3; 69];
        pdu[..5].copy_from_slice(&[65, 0, 6, 0, 12]);
        for split in 4..pdu.len() {
            let mut fragments = Fragments::default();
            assert_eq!(fragments.observe(FrameKind::Start, &pdu[..split]), None);
            assert_eq!(
                fragments.observe(FrameKind::Continuation, &pdu[split..]),
                Some(SmpCommand {
                    opcode: 12,
                    length: 65,
                    failure: 0
                })
            );
        }
    }
    #[test]
    fn failure_reason_alone_survives_a_split_and_new_cids_discard_partial_records() {
        let mut fragments = Fragments::default();
        assert_eq!(fragments.observe(FrameKind::Start, &[2, 0, 6, 0, 5]), None);
        assert_eq!(
            fragments.observe(FrameKind::Continuation, &[9]),
            Some(SmpCommand {
                opcode: 5,
                length: 2,
                failure: 9
            })
        );
        assert_eq!(fragments.observe(FrameKind::Start, &[2, 0, 6, 0, 5]), None);
        assert_eq!(fragments.observe(FrameKind::Start, &[2, 0, 4, 0, 5]), None);
        assert_eq!(fragments.observe(FrameKind::Continuation, &[9]), None);
        assert_eq!(
            fragments.observe(FrameKind::Start, &[2, 0, 6, 0, 5, 9, 0x42]),
            None
        );
    }
}
