#![cfg(feature = "ota")]
use fr8026d_chip::qspi::{Partition, ota::*};
use moteframe_ota::{Error, Geometry, Medium, Receiver, manifest};
use std::{cell::RefCell, rc::Rc};

struct Timing;
impl Geometry for Timing {
    const ERASE_BYTES: u32 = 4096;
    const CHECKPOINT_BYTES: u32 = 4096;
    const ERASE_US: u32 = 200_000;
    const PROGRAM_US: u32 = 1200;
}

#[derive(Clone)]
struct Journal(Rc<RefCell<BootState>>);
impl BootStore for Journal {
    fn load(&mut self) -> Result<BootState, Error> {
        Ok(*self.0.borrow())
    }
    fn replace(&mut self, expected: BootState, next: BootState) -> Result<(), Error> {
        let mut state = self.0.borrow_mut();
        if *state != expected {
            return Err(Error::Pending);
        }
        *state = next;
        Ok(())
    }
}
impl BoardPolicy for Journal {
    type Geometry = Timing;
    const SCAN_US: u32 = 300;
    const JOURNAL_US: u32 = 800;
    fn first_page(&self, image: Image, page: &[u8; 256]) -> Result<(), Error> {
        if image.area.range().start != 0x7000 || page[0] != 0xa5 {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Ram(Rc<RefCell<[u8; 4096]>>);
impl Medium for Ram {
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Error> {
        let i = (offset - 0x7000) as usize;
        out.copy_from_slice(&self.0.borrow()[i..i + out.len()]);
        Ok(())
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        assert_eq!(offset, 0x7000);
        self.0.borrow_mut().fill(0xff);
        Ok(())
    }
    fn program(&mut self, offset: u32, src: &[u8]) -> Result<(), Error> {
        let i = (offset - 0x7000) as usize;
        self.0.borrow_mut()[i..i + src.len()].copy_from_slice(src);
        Ok(())
    }
}

#[test]
fn download_pins_partition_and_digest_then_rolls_back_unconfirmed_trial_on_reset() {
    let a = Partition::new(0x2000..0x3000, &[]).unwrap();
    let b = Partition::new(0x7000..0x8000, &[]).unwrap();
    let active = Image {
        area: a,
        manifest: manifest(b"active").unwrap(),
    };
    let raw = [0xa5; 300];
    let trusted = manifest(&raw).unwrap();
    let candidate = Image {
        area: b,
        manifest: trusted,
    };
    let mut journal = Journal(Rc::new(RefCell::new(BootState::Stable(active))));
    let media = Ram(Rc::new(RefCell::new([0x77; 4096])));
    assert!(Staging::new(journal.clone(), a, a).is_err());
    let mut rx: Receiver<_, _, 256> = Receiver::with_policy(
        media.clone(),
        Staging::new(journal.clone(), a, b).unwrap(),
        trusted,
    );
    let mut begin = vec![1];
    begin.extend_from_slice(&trusted[..8]);
    rx.receive(&begin).unwrap();
    let mut data = vec![2, 0, 0, 0, 0];
    data.extend_from_slice(&raw);
    rx.receive(&data).unwrap();
    assert_eq!(journal.load(), Ok(BootState::Stable(active)));
    media.0.borrow_mut()[30] ^= 1;
    assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
    assert_eq!(journal.load(), Ok(BootState::Stable(active)));
    rx.receive(&begin).unwrap();
    rx.receive(&data).unwrap();
    rx.receive(&[3]).unwrap();
    rx.receive(&[3]).unwrap();
    assert_eq!(
        journal.load(),
        Ok(BootState::Pending {
            confirmed: active,
            trial: candidate
        })
    );
    assert_eq!(rx.receive(&begin), Err(Error::Pending));

    assert_eq!(confirm_trial(&mut journal, candidate), Err(Error::Invalid));
    assert_eq!(
        select_boot(&mut journal, |_| Ok(())),
        Ok(BootTarget::Trial(candidate))
    );
    assert_eq!(
        journal.load(),
        Ok(BootState::Attempted {
            confirmed: active,
            trial: candidate
        })
    );
    assert_eq!(
        select_boot(&mut journal, |_| Ok(())),
        Ok(BootTarget::Confirmed(active))
    );
    assert_eq!(journal.load(), Ok(BootState::Stable(active)));
    assert_eq!(confirm_trial(&mut journal, candidate), Err(Error::Invalid));
}

#[test]
fn confirmation_requires_matching_running_descriptor_and_pending_failure_keeps_fallback() {
    let a = Image {
        area: Partition::new(0x3000..0x4000, &[]).unwrap(),
        manifest: manifest(b"first").unwrap(),
    };
    let b = Image {
        area: Partition::new(0x8000..0xa000, &[]).unwrap(),
        manifest: manifest(b"second").unwrap(),
    };
    let pending = BootState::Pending {
        confirmed: a,
        trial: b,
    };
    let mut store = Journal(Rc::new(RefCell::new(pending)));
    assert_eq!(
        select_boot(&mut store, |image| if image == b {
            Err(Error::Invalid)
        } else {
            Ok(())
        }),
        Ok(BootTarget::Confirmed(a))
    );
    assert_eq!(store.load(), Ok(BootState::Stable(a)));
    *store.0.borrow_mut() = pending;
    assert_eq!(
        select_boot(&mut store, |_| Ok(())),
        Ok(BootTarget::Trial(b))
    );
    assert_eq!(confirm_trial(&mut store, a), Err(Error::Invalid));
    assert_eq!(confirm_trial(&mut store, b), Ok(()));
    assert_eq!(
        select_boot(&mut store, |_| Ok(())),
        Ok(BootTarget::Confirmed(b))
    );
}

#[test]
fn journal_recovers_committed_peer_after_torn_commit_and_rejects_overlapping_sectors() {
    use fr8026d_chip::qspi::ota::JournalStore;
    struct Flash {
        bytes: [u8; 8192],
        cut_marker: bool,
    }
    impl Medium for &mut Flash {
        fn read(&mut self, off: u32, out: &mut [u8]) -> Result<(), Error> {
            let pos = (off - 0x10000) as usize;
            out.copy_from_slice(&self.bytes[pos..pos + out.len()]);
            Ok(())
        }
        fn erase(&mut self, off: u32) -> Result<(), Error> {
            let pos = (off - 0x10000) as usize;
            self.bytes[pos..pos + 4096].fill(0xff);
            Ok(())
        }
        fn program(&mut self, off: u32, data: &[u8]) -> Result<(), Error> {
            let pos = (off - 0x10000) as usize;
            if self.cut_marker && pos % 4096 == 256 {
                self.bytes[pos..pos + 3].copy_from_slice(&data[..3]);
                return Err(Error::Media);
            }
            for (dst, src) in self.bytes[pos..].iter_mut().zip(data) {
                *dst &= src;
            }
            Ok(())
        }
    }
    let a = Partition::new(0x2000..0x3000, &[]).unwrap();
    let b = Partition::new(0x8000..0xa000, &[]).unwrap();
    let j0 = Partition::new(0x10000..0x11000, &[]).unwrap();
    let j1 = Partition::new(0x11000..0x12000, &[]).unwrap();
    let active = Image {
        area: a,
        manifest: manifest(b"active").unwrap(),
    };
    let trial = Image {
        area: b,
        manifest: manifest(b"new").unwrap(),
    };
    let pending = BootState::Pending {
        confirmed: active,
        trial,
    };
    let mut flash = Flash {
        bytes: [0xff; 8192],
        cut_marker: false,
    };
    assert!(JournalStore::new(&mut flash, [a, b], [j0, b]).is_err());
    assert!(JournalStore::new(&mut flash, [a, b], [j1, j1]).is_err());
    {
        let mut journal = JournalStore::new(&mut flash, [a, b], [j0, j1]).unwrap();
        assert_eq!(journal.load(), Err(Error::Invalid));
        journal.provision(active).unwrap();
        assert_eq!(journal.provision(trial), Err(Error::Pending));
    }
    flash.cut_marker = true;
    {
        let mut journal = JournalStore::new(&mut flash, [a, b], [j0, j1]).unwrap();
        assert_eq!(
            journal.replace(BootState::Stable(active), pending),
            Err(Error::Media)
        );
        assert_eq!(journal.load(), Ok(BootState::Stable(active)));
    }
    flash.cut_marker = false;
    let mut journal = JournalStore::new(&mut flash, [a, b], [j0, j1]).unwrap();
    journal.replace(BootState::Stable(active), pending).unwrap();
    assert_eq!(journal.load(), Ok(pending));
}

#[test]
fn board_map_verifies_slot_vectors_and_authentic_image_before_handoff() {
    let area = Partition::new(0x7000..0x8000, &[]).unwrap();
    let map = BootMap::new(0x1000_4000..0x1000_a000, 0x2000_4000..0x2000_8000).unwrap();
    for (xip, stack) in [
        (0x1000_4000..0x1010_0001, 0x2000_4000..0x2000_8000),
        (0x1000_4000..0x1000_a000, 0x2000_8000..0x2000_8000),
        (0x1000_4000..0x1000_a000, 0x2000_0000..0x2001_8008),
    ] {
        assert!(BootMap::new(xip, stack).is_err());
    }
    let mut bytes = [0xa5; 300];
    bytes[..4].copy_from_slice(&0x2000_8000u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0x1000_710du32.to_le_bytes());
    let image = Image {
        area,
        manifest: manifest(&bytes).unwrap(),
    };
    assert_eq!(map.verify(image, &bytes).unwrap().table, 0x1000_7000);
    bytes[250] ^= 1;
    assert_eq!(map.verify(image, &bytes), Err(Error::Invalid));
    for (sp, pc) in [
        (0x2000_4000u32, 0x1000_710du32),
        (0x2000_7ffc, 0x1000_710d),
        (0x2000_8008, 0x1000_710d),
        (0x2000_8000, 0x1000_710b),
        (0x2000_8000, 0x1000_710c),
        (0x2000_8000, 0x1000_712d),
    ] {
        bytes[..4].copy_from_slice(&sp.to_le_bytes());
        bytes[4..8].copy_from_slice(&pc.to_le_bytes());
        assert_eq!(map.vectors(image, &bytes), Err(Error::Invalid));
    }
}

#[test]
fn uncertain_watchdog_arm_releases_only_verified_confirmed_image_after_disarm() {
    let a = Image {
        area: Partition::new(0x2000..0x3000, &[]).unwrap(),
        manifest: manifest(b"active").unwrap(),
    };
    let b = Image {
        area: Partition::new(0x7000..0x8000, &[]).unwrap(),
        manifest: manifest(b"trial").unwrap(),
    };
    let pending = BootState::Pending {
        confirmed: a,
        trial: b,
    };
    let mut journal = Journal(Rc::new(RefCell::new(pending)));
    let mut calls = vec![];
    let target = prepare_boot(
        &mut journal,
        |_| Ok(()),
        |armed| {
            calls.push(armed);
            !armed
        },
    );
    assert_eq!(target, Ok(BootTarget::Confirmed(a)));
    assert_eq!(calls, vec![false, true, false]);
    assert_eq!(journal.load(), Ok(BootState::Stable(a)));
    *journal.0.borrow_mut() = pending;
    assert_eq!(
        prepare_boot(&mut journal, |_| Ok(()), |_| false),
        Err(Error::Media)
    );
    assert_eq!(journal.load(), Ok(pending));
    assert_eq!(
        prepare_boot(&mut journal, |_| Ok(()), |_| true),
        Ok(BootTarget::Trial(b))
    );
    assert_eq!(
        prepare_boot(&mut journal, |_| Ok(()), |_| true),
        Ok(BootTarget::Confirmed(a))
    );
}
