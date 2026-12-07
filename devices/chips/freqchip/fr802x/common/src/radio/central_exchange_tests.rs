//! Replay the order of link events seen while a Mac gated ATT on LL procedures.

extern crate std;
use core::cell::Cell;
use std::vec::Vec;

#[path = "hardware/central_probe/exchange.rs"]
mod exchange;

const CANCELLED: u32 = 27;

trait Diagnostics {
    fn store(&self, index: usize, value: u32);
    fn should_cancel(&self) -> bool;
}

#[derive(Default)]
struct Report {
    mtu: Cell<u32>,
}
impl Diagnostics for Report {
    fn store(&self, index: usize, value: u32) {
        if index == 24 {
            self.mtu.set(value);
        }
    }
    fn should_cancel(&self) -> bool {
        false
    }
}

struct Frame<'a> {
    kind: u8,
    bytes: &'a [u8],
}
enum LinkReceive<'a> {
    Connected,
    Acknowledged(u32),
    Received(Frame<'a>),
}
enum LinkProgress {
    Pending,
    Completed,
}

struct LinkSession<'a, D> {
    _report: &'a D,
    event: u32,
    version_ack: Option<u32>,
    tx: Option<(u32, u8)>,
    sent: Vec<u8>,
}

impl<D> LinkSession<'_, D> {
    fn try_transmit(&mut self, token: u32, llid: u8, bytes: &[u8]) -> Result<bool, u32> {
        assert!(self.tx.is_none(), "overwrote an unacknowledged descriptor");
        let opcode = if llid == 2 { bytes[4] } else { bytes[0] };
        self.tx = Some((token, llid));
        self.sent.push(opcode);
        Ok(true)
    }

    fn poll(&mut self, mut rx: impl FnMut(LinkReceive<'_>)) -> Result<LinkProgress, u32> {
        self.event += 1;
        if self.event == 1 {
            return Ok(LinkProgress::Pending);
        }
        if self.event == 2 {
            rx(LinkReceive::Connected);
        }
        if let Some((token, llid)) = self.tx {
            let version = llid == 3 && self.sent.last() == Some(&0x0c);
            if !version || self.version_ack == Some(self.event) {
                rx(LinkReceive::Acknowledged(token));
                self.tx = None;
                if llid == 3 && self.sent.last() == Some(&0x09) {
                    rx(LinkReceive::Received(Frame {
                        kind: 2,
                        bytes: &[3, 0, 4, 0, 3, 23, 0],
                    }));
                }
            }
        }
        if self.event == 5 {
            rx(LinkReceive::Received(Frame {
                kind: 3,
                bytes: &[0x0c, 8, 0xff, 0xff, 1, 0],
            }));
        } else if self
            .version_ack
            .is_some_and(|event| self.event == event + 4)
        {
            rx(LinkReceive::Received(Frame {
                kind: 3,
                bytes: &[0x0e, 0, 0, 0, 0, 0, 0, 0, 0],
            }));
        }
        assert!(self.event < 240, "unbounded exchange");
        Ok(LinkProgress::Completed)
    }
}

#[test]
fn late_version_ack_still_allows_feature_query_before_mtu() {
    for version_ack in [16, 25] {
        let report = Report::default();
        let mut link = LinkSession {
            _report: &report,
            event: 0,
            version_ack: Some(version_ack),
            tx: None,
            sent: Vec::new(),
        };
        assert_eq!(exchange::verify_data(&mut link, &report), Ok(()));
        assert_eq!(link.sent, [0x02, 0x0c, 0x09, 0x02]);
        assert_eq!(report.mtu.get(), 23);
    }
}

#[test]
fn missing_version_ack_expires_without_replacing_the_descriptor() {
    let report = Report::default();
    let mut link = LinkSession {
        _report: &report,
        event: 0,
        version_ack: None,
        tx: None,
        sent: Vec::new(),
    };
    assert_eq!(exchange::verify_data(&mut link, &report), Err(28));
    assert_eq!(link.sent, [0x02, 0x0c]);
    assert!(link.event > 150);
    assert_eq!(report.mtu.get(), 0);
}
