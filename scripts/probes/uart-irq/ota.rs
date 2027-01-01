//! One deterministic driver shared by the two firmware builds and the host.
//! Polling loops only accelerate a synthetic scheduler, one tick per step.

use crate::ota_port::{Port, STAGE};
use core::task::Poll;
use mh1902t_chip::peripherals::qspi::{BASE, offline::Image};
use moteframe_ota::{
    durable::{
        Backend, Command, Error, Event, Layout, Limits, Progress, Receiver, Release, SECTOR,
        Storage,
    },
    manifest,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Case {
    Normal,
    Corrupt,
    Cut,
    WrongRelease,
}

const LIMITS: Limits = Limits {
    ticks: 2048,
    polls: 1800,
};

fn expect<B: Backend>(
    rx: &mut Receiver<'_, B>,
    now: &mut u32,
    cmd: Option<Command<'_>>,
    expected: Event,
) -> Result<(), Error> {
    if let Some(request) = cmd {
        rx.start(request, *now)?;
    }
    for _ in 0..=LIMITS.polls {
        *now = now.wrapping_add(1);
        if let Poll::Ready(event) = rx.poll(*now, true) {
            assert_eq!(event?, expected);
            return Ok(());
        }
    }
    panic!()
}

fn transfer<const N: usize>(
    owner: &mut Storage<Port<'_, N>>,
    map: &Layout,
    raw: &[u8],
    case: Case,
) -> Result<(u64, u32), Error> {
    // Synthetic, independently pinned input. Production trust is board policy.
    let approve = |class| Release::pinned([class; 32], 2, map.active.start, manifest(raw).unwrap());
    let mut now = 0;
    let before = {
        let mut rx = Receiver::open(owner, map, approve(1), 1, LIMITS, now)?;
        expect(&mut rx, &mut now, None, Event::Empty)?;
        expect(&mut rx, &mut now, Some(Command::Begin), Event::Receiving)?;
        for frame in raw[..4500].chunks(15) {
            let off = rx.progress().received;
            expect(
                &mut rx,
                &mut now,
                Some(Command::Data(off, frame)),
                Event::Accepted,
            )?;
        }
        assert_eq!(
            rx.progress(),
            Progress {
                received: 4500,
                verified: 4352,
                durable: 4096
            }
        );
        assert_eq!(rx.backend().first_sector, 17);
        rx.backend().issued()
    };

    // No receiver, offset, frame or hash state is kept from the first session.
    // The new sender uses the revalidated journal, even for an unaligned tail.
    let after = {
        let class = if case == Case::WrongRelease { 2 } else { 1 };
        let mut rx = Receiver::open(owner, map, approve(class), 1, LIMITS, now)?;
        expect(&mut rx, &mut now, None, Event::ResumeAt(SECTOR))?;
        let at = rx.progress().durable;
        assert_eq!(rx.backend().issued(), before);
        expect(
            &mut rx,
            &mut now,
            Some(Command::Resume(at)),
            Event::Receiving,
        )?;
        for frame in raw[at as usize..].chunks(239) {
            let off = rx.progress().received;
            let mut bytes = [0; 239];
            bytes[..frame.len()].copy_from_slice(frame);
            if case == Case::Corrupt && off as usize + frame.len() == raw.len() {
                bytes[frame.len() - 1] ^= 1;
            }
            let cmd = Command::Data(off, &bytes[..frame.len()]);
            expect(&mut rx, &mut now, Some(cmd), Event::Accepted)?;
        }
        expect(&mut rx, &mut now, Some(Command::Finish), Event::Verified)?;
        assert_eq!(rx.progress().durable as usize, raw.len());
        assert_eq!(rx.backend().first_sector, 17);
        let count = rx.backend().issued();
        expect(&mut rx, &mut now, Some(Command::Finish), Event::Verified)?;
        assert_eq!(rx.backend().issued(), count);
        count
    };
    let mut rx = Receiver::open(owner, map, approve(1), 1, LIMITS, now)?;
    expect(&mut rx, &mut now, None, Event::Verified)?;
    assert_eq!(rx.progress().durable as usize, raw.len());
    assert_eq!(rx.backend().issued(), after);
    Ok((after, now))
}

pub(super) fn exercise<const N: usize>(
    origin: u32,
    raw: &[u8],
    case: Case,
) -> Result<(u64, u32), Error> {
    let end = STAGE + N as u32;
    let map = Layout {
        flash: BASE..BASE + 524_288,
        boot_end: BASE + SECTOR,
        active: origin..origin + 131_072,
        candidate: STAGE..end - 2 * SECTOR,
        journals: [end - 2 * SECTOR, end - SECTOR],
        ram: 0x2000_0000..0x2001_0000,
        vector_bytes: 196,
    };
    let mut image = Image::<N>::new(STAGE, STAGE..end);
    let result = {
        let mut owner = Storage::new(Port::fresh(&mut image, map.journals, case == Case::Cut));
        let result = transfer(&mut owner, &map, raw, case);
        if case == Case::Cut {
            let suspect = owner.suspect().unwrap();
            assert_eq!(
                (suspect.address, suspect.bytes, suspect.cause),
                (STAGE, 256, Error::Uncertain)
            );
            let approval = Release::pinned([1; 32], 2, origin, manifest(raw).unwrap());
            assert!(matches!(
                Receiver::open(&mut owner, &map, approval, 1, LIMITS, 0),
                Err(Error::Uncertain)
            ));
        } else {
            assert!(owner.suspect().is_none());
        }
        result
    };
    if case == Case::Cut {
        assert_eq!(&image.bytes()[..256], &raw[..256]);
        // Two fixture erases, initial body + tag, then sector erase + lost page ACK.
        assert_eq!(image.issued(), 6);
    }
    if let Ok((commands, _)) = result {
        assert_eq!(commands, image.issued());
        assert_eq!(&image.bytes()[..raw.len()], raw);
    }
    result
}
