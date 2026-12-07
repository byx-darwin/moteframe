//! Optional fixed-bearer ATT write-response acknowledgement tracking.
use crate::{FrameKind, LinkFrame};

/// The reply expected for one serialized ATT Write Request on CID 0x0004.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttWriteReply {
    /// ATT Write Response (0x13); success has no attribute handle on the wire.
    Accepted,
    /// ATT Error Response (0x01) for Write Request (0x12) and this attribute.
    Rejected {
        /// ATT attribute handle from the request, not the HCI link handle.
        handle: u16,
    },
    /// Either type of reply for this request, when its outcome is not known yet.
    Any {
        /// ATT attribute handle to match if the reply is an error.
        handle: u16,
    },
}

impl AttWriteReply {
    fn matches(self, reply: Self) -> bool {
        match (self, reply) {
            (Self::Any { .. } | Self::Accepted, Self::Accepted) => true,
            (Self::Any { handle } | Self::Rejected { handle }, Self::Rejected { handle: seen }) => {
                handle == seen
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiptState {
    Idle,
    AwaitingHost(AttWriteReply),
    AwaitingAck(u8),
    Acknowledged,
    // An old response might still be in the Host queue. Do not rearm this link.
    Invalid,
}

impl ReceiptState {
    pub(crate) fn admitted(&mut self, frame: &LinkFrame, pending_acl: u8) {
        let expected = match *self {
            Self::AwaitingHost(expected) => Some(expected),
            Self::AwaitingAck(_) | Self::Acknowledged => None,
            Self::Idle | Self::Invalid => return,
        };
        if frame.kind() != FrameKind::Start {
            return;
        }
        let bytes = frame.payload();
        let seen = match bytes {
            [1, 0, 4, 0, 0x13] => Some(AttWriteReply::Accepted),
            [_, _, 4, 0, 0x13, ..] => None,
            [_, _, 4, 0, 0x01, 0x12, ..] => match *bytes {
                [5, 0, 4, 0, 0x01, 0x12, low, high, status] if status != 0 => {
                    Some(AttWriteReply::Rejected {
                        handle: u16::from_le_bytes([low, high]),
                    })
                }
                _ => None,
            },
            _ => return,
        };
        let matched = expected
            .zip(seen)
            .is_some_and(|(expect, reply)| expect.matches(reply));
        // Host ACLs complete in enqueue order. The completion flag is emitted
        // only for the final radio fragment; interleaved LL control uses no credit.
        *self = if matched {
            Self::AwaitingAck(pending_acl)
        } else {
            Self::Invalid
        };
    }

    pub(crate) fn complete_host(&mut self) {
        if let Self::AwaitingAck(remaining) = *self {
            *self = if remaining == 1 {
                Self::Acknowledged
            } else {
                Self::AwaitingAck(remaining - 1)
            };
        }
    }

    pub(crate) fn release(&mut self) {
        *self = match *self {
            Self::AwaitingHost(_) | Self::AwaitingAck(_) | Self::Invalid => Self::Invalid,
            Self::Idle | Self::Acknowledged => Self::Idle,
        };
    }
}
