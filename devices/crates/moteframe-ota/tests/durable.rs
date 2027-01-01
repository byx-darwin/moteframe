//! Step and reboot tests. The storage owner outlives every receiver.
#![cfg(feature = "durable")]
#![allow(
    clippy::unwrap_used,
    reason = "fixture invariants and expected successful steps"
)]

use core::{ops::Range, task::Poll};
use moteframe_ota::{durable::*, manifest};
use std::cell::RefCell;

#[path = "durable/image.rs"]
mod image;
#[path = "durable/recovery.rs"]
mod recovery;
#[path = "durable/stream.rs"]
mod stream;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inject {
    None,
    Busy,
    Late,
    Historical,
    UnknownRead,
    Deny,
    FailRead,
    Refuse,
    Lost,
    Block,
    Corrupt,
    FailedPoll,
}

const RUN: u32 = 0x101_0000;
const STAGE: u32 = RUN + 0x2_0000;
const LOG: u32 = STAGE + 0x2_0000;
const MAP: Layout = Layout {
    flash: 0x100_0000..0x108_0000,
    boot_end: RUN,
    active: RUN..STAGE,
    candidate: STAGE..LOG,
    journals: [LOG, LOG + 4096],
    ram: 0x2000_0000..0x2001_0000,
    vector_bytes: 196,
};
const LIMITS: Limits = Limits {
    ticks: 10000,
    polls: 5000,
};

#[derive(Clone)]
struct Model {
    bytes: Vec<u8>,
    calls: usize,
    writes: Vec<(u32, usize)>,
    ticket: Option<u32>,
    inject: Inject,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            bytes: vec![0xff; 0x2_2000],
            calls: 0,
            writes: vec![],
            ticket: None,
            inject: Inject::None,
        }
    }
}

#[derive(Default)]
struct Port(RefCell<Model>);
impl std::ops::Deref for Port {
    type Target = RefCell<Model>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Backend for &Port {
    fn permits(&self, range: Range<u32>) -> bool {
        self.borrow().inject != Inject::Deny && range.start >= STAGE && range.end <= LOG + 8192
    }

    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<Poll<()>, Fault> {
        let mut m = self.borrow_mut();
        m.calls += 1;
        assert!(out.len() <= 256 && m.ticket.is_none());
        if m.inject == Inject::UnknownRead {
            return Err(Fault::Uncertain);
        }
        if m.inject == Inject::FailRead {
            return Err(Fault::Refused);
        }
        if m.inject == Inject::Block {
            return Ok(Poll::Pending);
        }
        let begin = (address - STAGE) as usize;
        out.copy_from_slice(&m.bytes[begin..begin + out.len()]);
        Ok(Poll::Ready(()))
    }

    fn submit(&mut self, ticket: u32, address: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault> {
        let mut m = self.borrow_mut();
        m.calls += 1;
        assert!(m.ticket.is_none());
        if m.inject == Inject::Refuse {
            return Err(Fault::Refused);
        }
        if m.inject == Inject::Block {
            return Ok(Poll::Pending);
        }
        let i = (address - STAGE) as usize;
        let n = match cmd {
            Mutation::Erase => {
                assert_eq!(i % 4096, 0);
                m.bytes[i..i + 4096].fill(0xff);
                4096
            }
            Mutation::Program(data) => {
                assert!(i % 256 + data.len() <= 256);
                for (b, v) in m.bytes[i..].iter_mut().zip(data) {
                    assert_eq!(*b & v, *v);
                    *b = *v;
                }
                data.len()
            }
        };
        m.writes.push((address, n));
        m.ticket = Some(ticket);
        if m.inject == Inject::Lost {
            return Err(Fault::Uncertain);
        }
        Ok(Poll::Ready(()))
    }

    fn complete(&mut self) -> Result<Poll<u32>, Fault> {
        let mut m = self.borrow_mut();
        m.calls += 1;
        let ticket = m.ticket.unwrap();
        if m.inject == Inject::Historical {
            return Ok(Poll::Ready(ticket - 1));
        }
        if m.inject == Inject::FailedPoll {
            return Err(Fault::Uncertain);
        }
        if m.inject == Inject::Busy {
            return Ok(Poll::Pending);
        }
        m.ticket = None;
        Ok(Poll::Ready(if m.inject == Inject::Late {
            ticket - 1
        } else {
            ticket
        }))
    }
}

fn payload(len: usize) -> Vec<u8> {
    let mut data: Vec<_> = (0..len)
        .map(|i| i.to_le_bytes()[0].wrapping_mul(37))
        .collect();
    data[..196].fill(0);
    data[..4].copy_from_slice(&MAP.ram.end.to_le_bytes());
    data[4..8].copy_from_slice(&(RUN + 197).to_le_bytes());
    data
}

fn pin(data: &[u8]) -> Release {
    Release::pinned([0x51; 32], 8, RUN, manifest(data).unwrap())
}

type Rx<'a, 'm> = Receiver<'a, &'m Port>;

fn drive(rx: &mut Rx<'_, '_>) -> Result<Event, Error> {
    for _ in 0..5001 {
        let before = rx.backend().borrow().calls;
        let status = rx.poll(1, true);
        assert!(rx.backend().borrow().calls - before <= 1);
        if let Poll::Ready(r) = status {
            return r;
        }
    }
    panic!("unbounded polling")
}

fn send(rx: &mut Rx<'_, '_>, cmd: Command<'_>) -> Result<Event, Error> {
    rx.start(cmd, 0)?;
    drive(rx)
}

fn open<'a, 'm>(s: &'a mut Storage<&'m Port>, data: &[u8]) -> Rx<'a, 'm> {
    Receiver::open(s, &MAP, pin(data), 7, LIMITS, 0).unwrap()
}

fn feed(rx: &mut Rx<'_, '_>, data: &[u8], at: u32, frame: usize) {
    let mut start = at;
    for block in data.chunks(frame) {
        assert_eq!(send(rx, Command::Data(start, block)), Ok(Event::Accepted));
        start += u32::try_from(block.len()).unwrap();
        let p = rx.progress();
        assert_eq!(p.received, start);
        assert!(p.durable <= p.verified && p.verified <= p.received);
    }
}

#[test]
fn ram_loss_reconstructs_only_the_committed_sector_then_finish_is_read_only() {
    let m = Port::default();
    let mut storage = Storage::new(&m);
    let data = payload(8193);
    {
        let mut rx = open(&mut storage, &data);
        assert_eq!(drive(&mut rx), Ok(Event::Empty));
        assert_eq!(send(&mut rx, Command::Begin), Ok(Event::Receiving));
        feed(&mut rx, &data[..4500], 0, 15);
        assert_eq!(
            rx.progress(),
            Progress {
                received: 4500,
                verified: 4352,
                durable: 4096
            }
        );
    }
    let before = m.borrow().writes.len();
    {
        let mut rx = open(&mut storage, &data);
        assert_eq!(drive(&mut rx), Ok(Event::ResumeAt(4096)));
        assert_eq!(send(&mut rx, Command::Resume(4097)), Err(Error::Order));
    }
    assert_eq!(m.borrow().writes.len(), before);
    {
        let mut rx = open(&mut storage, &data);
        assert_eq!(drive(&mut rx), Ok(Event::ResumeAt(4096)));
        assert_eq!(send(&mut rx, Command::Resume(4096)), Ok(Event::Receiving));
        feed(&mut rx, &data[4096..], 4096, 239);
        assert_eq!(rx.progress().durable, 8192);
        assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
        assert_eq!(rx.progress().durable, 8193);
        let done = m.borrow().writes.len();
        assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
        assert_eq!(m.borrow().writes.len(), done);
    }
    let done = m.borrow().writes.len();
    let mut rx = open(&mut storage, &data);
    assert_eq!(drive(&mut rx), Ok(Event::Verified));
    assert_eq!(send(&mut rx, Command::Finish), Ok(Event::Verified));
    let model = m.borrow();
    assert_eq!(model.writes.len(), done);
    assert_eq!(&model.bytes[..data.len()], data);
    assert!(
        model.writes[before..]
            .iter()
            .all(|&(a, _)| a >= STAGE + 4096)
    );
}
