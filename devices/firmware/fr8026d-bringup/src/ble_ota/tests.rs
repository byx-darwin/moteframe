extern crate std;
use super::*;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use fr8026d_chip::qspi::{
    Partition,
    ota::{BoardPolicy, BootState, BootStore, Geometry, Image, manifest},
};
use moteframe_wearable_protocol::{Frame, SoftwareAuth, device_proof, installation_key};
use std::{cell::RefCell, rc::Rc, vec::Vec};

struct Timing;
impl Geometry for Timing {
    const ERASE_BYTES: u32 = 4096;
    const CHECKPOINT_BYTES: u32 = 4096;
    const ERASE_US: u32 = 40_000;
    const PROGRAM_US: u32 = 1000;
}

#[derive(Clone)]
struct Journal(Rc<RefCell<BootState>>);
impl BootStore for Journal {
    fn load(&mut self) -> Result<BootState, OtaError> {
        Ok(*self.0.borrow())
    }
    fn replace(&mut self, old: BootState, new: BootState) -> Result<(), OtaError> {
        assert_eq!(self.load()?, old);
        *self.0.borrow_mut() = new;
        Ok(())
    }
}
impl BoardPolicy for Journal {
    type Geometry = Timing;
    const SCAN_US: u32 = 500;
    const JOURNAL_US: u32 = 600;
    fn first_page(&self, _: Image, page: &[u8; 256]) -> Result<(), OtaError> {
        if page[0] == 0xab {
            Ok(())
        } else {
            Err(OtaError::Invalid)
        }
    }
}

#[derive(Clone)]
struct Memory(Rc<RefCell<[u8; 8192]>>);
impl Medium for Memory {
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), OtaError> {
        let i = (offset - 0x3000) as usize;
        out.copy_from_slice(&self.0.borrow()[i..i + out.len()]);
        Ok(())
    }
    fn erase(&mut self, offset: u32) -> Result<(), OtaError> {
        let i = (offset - 0x3000) as usize;
        assert!(i == 0 || i == 4096);
        self.0.borrow_mut()[i..i + 4096].fill(0xff);
        Ok(())
    }
    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), OtaError> {
        let i = (offset - 0x3000) as usize;
        self.0.borrow_mut()[i..i + data.len()].copy_from_slice(data);
        Ok(())
    }
}

fn authenticate<const R: usize>(link: &mut Transfer<'_, Memory, Journal, R>, number: u8) {
    let id = [3; 16];
    let device = [4; 6];
    let root = [5; 16];
    let mut auth = SoftwareAuth::new(device, root, || Ok([number; 16]));
    let request = Frame::new(0, 1, &id).unwrap();
    let challenge = link.control(100, request.as_bytes(), &mut auth).unwrap();
    let (_, _, bytes) = Frame::decode(challenge.as_bytes()).unwrap();
    assert_eq!(bytes[0], 0);
    let proof = device_proof(
        &installation_key(&root, &device, &id),
        &device,
        &id,
        bytes[1..].try_into().unwrap(),
    );
    let response = link
        .control(101, Frame::new(0, 2, &proof).unwrap().as_bytes(), &mut auth)
        .unwrap();
    assert_eq!(Frame::decode(response.as_bytes()), Some((0, 2, &[0][..])));
}

#[test]
fn att_capacity_failure_does_not_partially_register_the_update_services() {
    let ids = Uuids {
        app_service: [1; 16],
        control_write: [2; 16],
        control_notify: [3; 16],
        ota_service: [4; 16],
        ota_write: [5; 16],
    };
    let mut short = AttributeTable::<NoopRawMutex, 8>::new();
    assert!(matches!(
        Profile::register(&mut short, ids),
        Err(Error::InsufficientSpace)
    ));
    assert!(short.is_empty());
    let mut full = AttributeTable::<NoopRawMutex, 9>::new();
    for bad in [[0; 16], [0xff; 16], ids.ota_write] {
        assert!(matches!(
            Profile::register(
                &mut full,
                Uuids {
                    control_write: bad,
                    ..ids
                }
            ),
            Err(Error::InvalidValue)
        ));
        assert!(full.is_empty());
    }
    let profile = Profile::register(&mut full, ids).unwrap();
    assert_eq!(full.len(), 9);
    assert!(profile.notify.cccd_handle.is_some());
}

#[test]
fn every_write_and_pending_poll_requires_the_current_secure_granted_session() {
    let a = Partition::new(0x1000..0x2000, &[]).unwrap();
    let b = Partition::new(0x3000..0x4000, &[]).unwrap();
    let active = Image {
        area: a,
        manifest: manifest(b"current").unwrap(),
    };
    let trusted = manifest(&[0xab; 12]).unwrap();
    let mut begin = std::vec![1];
    begin.extend_from_slice(&trusted[..8]);
    let mut data = std::vec![2, 0, 0, 0, 0];
    data.extend_from_slice(&[0xab; 12]);
    let mut resume = std::vec![4];
    resume.extend_from_slice(&trusted[..8]);
    resume.extend_from_slice(&[0; 4]);
    let mut journal = Journal(Rc::new(RefCell::new(BootState::Stable(active))));
    let medium = Memory(Rc::new(RefCell::new([0x57; 8192])));
    let target = Staging::new(journal.clone(), a, b).unwrap();
    let mut rx = Receiver::<_, _, 256, 15>::with_policy(medium.clone(), target, trusted);
    {
        let mut link = Transfer::new(&mut rx);
        link.update(false, true, 23);
        assert_eq!(
            link.poll(&begin, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_ENCRYPTION))
        );
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&begin, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        authenticate(&mut link, 7);
        assert_eq!(
            link.poll(&begin, |_| false, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        assert_eq!(
            link.poll(&begin, |id| *id == [3; 16], |_| true),
            Poll::Ready(Ok(()))
        );
        assert_eq!(link.poll(&data, |_| true, |us| us < 41_000), Poll::Pending);
        let mut budget = WriteBudget::new(100);
        let mut timed =
            |now, allowed| link.poll_window(&data, |_| true, |_| allowed, now, &mut budget);
        // The radio grants the window, but the erase cannot fit in its last millisecond.
        assert_eq!(timed(24_099, true), Poll::Pending);
        assert_eq!(
            timed(24_100, false),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_RESOURCES))
        );
        assert_eq!(medium.0.borrow()[0], 0x57);
        assert_eq!(
            link.poll(&data, |_| false, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        assert_eq!(medium.0.borrow()[0], 0x57);
    }
    {
        let mut link = Transfer::new(&mut rx);
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&resume, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        authenticate(&mut link, 8);
        assert_eq!(
            link.poll(&data, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        // The same dispatcher serves SMP input, OOB, pairing failures and parameter
        // requests. A failed pairing invalidates even a still-encrypted host snapshot.
        let mut seen = Vec::new();
        for event in [
            GattConnectionEvent::<ble_host_trouble::HostPacketPool>::PassKeyInput,
            GattConnectionEvent::OobRequest,
            GattConnectionEvent::PairingFailed(Error::InvalidValue),
        ] {
            let mut forward = async |e| {
                seen.push(match e {
                    GattConnectionEvent::PassKeyInput => 1,
                    GattConnectionEvent::OobRequest => 2,
                    GattConnectionEvent::PairingFailed(_) => 3,
                    _ => panic!(),
                });
                Ok(())
            };
            let done = core::pin::pin!(link.forward(event, &mut forward));
            let mut cx = core::task::Context::from_waker(Waker::noop());
            assert!(matches!(
                core::future::Future::poll(done, &mut cx),
                Poll::Ready(Ok(()))
            ));
        }
        assert_eq!(seen, [1, 2, 3]);
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&resume, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        authenticate(&mut link, 9);
        assert_eq!(link.poll(&resume, |_| true, |_| true), Poll::Ready(Ok(())));
        assert_eq!(
            link.poll(&[5], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        assert_eq!(link.poll(&data, |_| true, |_| true), Poll::Ready(Ok(())));
        let mut permits = Vec::new();
        assert_eq!(
            link.poll(
                &[3],
                |_| true,
                |us| {
                    permits.push(us);
                    true
                }
            ),
            Poll::Pending
        );
        assert_eq!(journal.load(), Ok(BootState::Stable(active)));
        assert_eq!(
            link.poll(
                &[3],
                |_| true,
                |us| {
                    permits.push(us);
                    true
                }
            ),
            Poll::Ready(Ok(()))
        );
        assert_eq!(permits, [500, 600]);
        assert!(
            matches!(journal.load(),Ok(BootState::Pending{trial,..}) if trial.area==b && trial.manifest==trusted)
        );
        // A durable FINISH alone cannot reset a device. Even a valid peer has
        // to consume its Write Response and explicitly activate this session.
        assert_eq!(
            link.poll(&[5], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        link.acknowledged(3);
        assert_eq!(link.disconnected(0x13, |_| true), SessionEnd::Disconnected);
        let stable_pending = journal.load().unwrap();
        drop(link);
        let mut link = Transfer::new(&mut rx);
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&[5], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        authenticate(&mut link, 10);
        assert_eq!(
            link.poll(&[5], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        assert_eq!(link.poll(&[3], |_| true, |_| true), Poll::Ready(Ok(())));
        assert_eq!(journal.load(), Ok(stable_pending));
        link.acknowledged(3);
        assert_eq!(link.poll(&[5], |_| true, |_| true), Poll::Ready(Ok(())));
        assert_eq!(link.disconnected(0x13, |_| true), SessionEnd::Disconnected);
        link.acknowledged(5);
        assert_eq!(link.disconnected(0x08, |_| true), SessionEnd::Disconnected);
        assert_eq!(link.disconnected(0x13, |_| false), SessionEnd::Disconnected);
        assert_eq!(link.disconnected(0x13, |_| true), SessionEnd::Activate);
        link.update(true, false, 23);
        assert_eq!(
            link.poll(&[3], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::CCCD_IMPROPERLY_CONFIGURED))
        );
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&[3], |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
    }
}

#[test]
fn resumes_at_the_last_confirmed_sector_after_a_new_app_proof() {
    let a = Partition::new(0x1000..0x2000, &[]).unwrap();
    let b = Partition::new(0x3000..0x5000, &[]).unwrap();
    let active = Image {
        area: a,
        manifest: manifest(b"active").unwrap(),
    };
    let mut journal = Journal(Rc::new(RefCell::new(BootState::Stable(active))));
    let medium = Memory(Rc::new(RefCell::new([0x57; 8192])));
    let target = Staging::new(journal.clone(), a, b).unwrap();
    let mut raw = [0x24; 4101];
    raw[0] = 0xab;
    raw[4096..].copy_from_slice(b"final");
    let trusted = manifest(&raw).unwrap();
    let mut rx = Receiver::<_, _, 256, 239>::with_policy(medium.clone(), target, trusted);
    let mut begin = std::vec![1];
    begin.extend_from_slice(&trusted[..8]);
    let mut resume = std::vec![4];
    resume.extend_from_slice(&trusted[..8]);
    resume.extend_from_slice(&4096u32.to_le_bytes());
    {
        let mut link = Transfer::new(&mut rx);
        link.update(true, true, 247);
        authenticate(&mut link, 1);
        assert_eq!(link.poll(&begin, |_| true, |_| true), Poll::Ready(Ok(())));
        // Both 65- and 247-byte MTUs bound genuine DATA writes before staging.
        link.update(true, true, 65);
        let mut short_overflow = std::vec![2, 0, 0, 0, 0];
        short_overflow.extend_from_slice(&raw[..58]);
        assert_eq!(
            link.poll(&short_overflow, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        short_overflow.pop();
        assert_eq!(
            link.poll(&short_overflow, |_| true, |_| true),
            Poll::Ready(Ok(()))
        );
        link.update(true, true, 247);
        let mut oversized = std::vec![2, 0, 0, 0, 0];
        oversized.extend_from_slice(&raw[..240]);
        assert_eq!(
            link.poll(&oversized, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::VALUE_NOT_ALLOWED))
        );
        for (i, chunk) in raw[57..4098].chunks(239).enumerate() {
            let mut data = std::vec![2];
            data.extend_from_slice(&(57 + i as u32 * 239).to_le_bytes());
            data.extend_from_slice(chunk);
            let result = link.poll(&data, |_| true, |_| true);
            if result.is_pending() {
                assert_eq!(link.poll(&data, |_| true, |_| true), Poll::Ready(Ok(())));
            } else {
                assert_eq!(result, Poll::Ready(Ok(())));
            }
        }
    }
    {
        let mut link = Transfer::new(&mut rx);
        link.update(true, true, 23);
        assert_eq!(
            link.poll(&resume, |_| true, |_| true),
            Poll::Ready(Err(AttErrorCode::INSUFFICIENT_AUTHORISATION))
        );
        authenticate(&mut link, 2);
        assert_eq!(link.poll(&resume, |_| true, |_| true), Poll::Ready(Ok(())));
        let mut data = std::vec![2];
        data.extend_from_slice(&4096u32.to_le_bytes());
        data.extend_from_slice(&raw[4096..]);
        assert_eq!(link.poll(&data, |_| true, |_| true), Poll::Ready(Ok(())));
        // One verified page per ATT request. Even continuous progress must yield
        // a response before the transaction expires, without restarting the scan.
        for page in 0..17 {
            let started = page * 24_000;
            let mut request = WriteBudget::new(started);
            assert_eq!(
                link.poll_window(&[3], |_| true, |_| true, started + 23_990, &mut request),
                Poll::Pending
            );
            assert_eq!(
                link.poll_window(&[3], |_| true, |_| true, started + 24_000, &mut request),
                Poll::Ready(Err(AttErrorCode::PROCEDURE_ALREADY_IN_PROGRESS))
            );
            assert_eq!(journal.load(), Ok(BootState::Stable(active)));
        }
        assert_eq!(link.poll(&[3], |_| true, |_| true), Poll::Ready(Ok(())));
    }
    assert_eq!(&medium.0.borrow()[..4101], &raw);
    assert!(matches!(journal.load(), Ok(BootState::Pending { trial,.. }) if trial.area==b));
}
