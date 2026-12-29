use core::ops::Range;
use fr8029d_bringup::{
    boot_journal::{self, append},
    boot_policy::{BOOT_STATE_A, BOOT_STATE_B, BootState, Image, Slot},
    flash_layout::{CONFIG_A, CONFIG_B, FLASH_ENV},
    ota::{self, Error},
};
use sha2::{Digest, Sha256};

const SECTOR: usize = 4096;

pub(super) struct Nor {
    pub(super) bytes: Vec<u8>,
    allowed: Slot,
    pub(super) erases: Vec<u32>,
    pub(super) writes: usize,
    pub(super) fail_journal_marker: bool,
    // Skip N journal mutations, persist a prefix of the next, then lose the reply.
    pub(super) journal_cut: Option<(usize, usize)>,
    pub(super) interrupted: bool,
    pub(super) fail_slot_read: Option<u32>,
    #[cfg(feature = "ble-dual-role-runner")]
    pub(super) idle_protected: bool,
}

impl Nor {
    pub(super) fn new(running: Slot, target: Slot, confirmed: &[u8]) -> Self {
        let mut bytes = vec![0x33; 1 << 20];
        for (region, value) in [(FLASH_ENV, 0xa5), (CONFIG_A, 0x58), (CONFIG_B, 0x3e)] {
            bytes[span(region)].fill(value);
        }
        for range in [BOOT_STATE_A, BOOT_STATE_B] {
            bytes[span(range)].fill(0xff);
        }
        let start = running.physical_range().start as usize;
        bytes[start..start + confirmed.len()].copy_from_slice(confirmed);
        let mut nor = Self {
            bytes,
            allowed: target,
            erases: Vec::new(),
            writes: 0,
            fail_journal_marker: false,
            journal_cut: None,
            interrupted: false,
            fail_slot_read: None,
            #[cfg(feature = "ble-dual-role-runner")]
            idle_protected: true,
        };
        append(
            &mut &mut nor,
            None,
            BootState::new(descriptor(running, confirmed)),
        )
        .unwrap();
        nor
    }

    fn cut_prefix(&mut self, len: usize) -> Option<usize> {
        let (skip, keep) = self.journal_cut.take()?;
        if skip > 0 {
            self.journal_cut = Some((skip - 1, keep));
            return None;
        }
        assert!(keep <= len);
        Some(keep)
    }

    fn read(&self, offset: u32, out: &mut [u8]) {
        let start = offset as usize;
        out.copy_from_slice(&self.bytes[start..start + out.len()]);
    }

    pub(super) fn erase(&mut self, offset: u32) {
        assert!(!self.interrupted, "erase after cut");
        let start = offset as usize;
        self.bytes[start..start + SECTOR].fill(0xff);
        self.erases.push(offset);
    }

    pub(super) fn program(&mut self, offset: u32, bytes: &[u8]) {
        assert!(!self.interrupted, "program after cut");
        assert!((offset as usize % 256) + bytes.len() <= 256);
        self.writes += 1;
        let start = offset as usize;
        for (cell, &value) in self.bytes[start..start + bytes.len()].iter_mut().zip(bytes) {
            assert_eq!(*cell & value, value);
            *cell &= value;
        }
    }
}

impl ota::Medium for &mut Nor {
    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Error> {
        assert!(within(self.allowed.physical_range(), offset, out.len()));
        if self.fail_slot_read == Some(offset) {
            return Err(Error::Invalid);
        }
        Nor::read(self, offset, out);
        Ok(())
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        assert!(within(self.allowed.physical_range(), offset, SECTOR));
        Nor::erase(self, offset);
        Ok(())
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        assert!(within(self.allowed.physical_range(), offset, bytes.len()));
        Nor::program(self, offset, bytes);
        Ok(())
    }
}

impl boot_journal::Medium for &mut Nor {
    type Error = Error;

    fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Error> {
        assert!(journal_span(offset, out.len()));
        #[cfg(feature = "ble-dual-role-runner")]
        assert!(
            self.idle_protected,
            "the journal must not be read while NOR is busy"
        );
        Nor::read(self, offset, out);
        Ok(())
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        assert!(journal_span(offset, SECTOR));
        if let Some(prefix) = self.cut_prefix(SECTOR) {
            self.erases.push(offset);
            self.bytes[offset as usize..][..prefix].fill(0xff);
            self.interrupted = true;
            return Err(Error::Media);
        }
        Nor::erase(self, offset);
        Ok(())
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        assert!(journal_span(offset, bytes.len()));
        if let Some(prefix) = self.cut_prefix(bytes.len()) {
            Nor::program(self, offset, &bytes[..prefix]);
            self.interrupted = true;
            return Err(Error::Media);
        }
        if self.fail_journal_marker && offset % 4096 == 256 {
            return Err(Error::Media);
        }
        Nor::program(self, offset, bytes);
        Ok(())
    }
}

fn span(range: Range<u32>) -> Range<usize> {
    range.start as usize..range.end as usize
}

fn within(range: Range<u32>, offset: u32, count: usize) -> bool {
    range.contains(&offset) && count <= (range.end - offset) as usize
}

pub(super) fn journal_span(offset: u32, count: usize) -> bool {
    within(BOOT_STATE_A, offset, count) || within(BOOT_STATE_B, offset, count)
}

pub(super) fn descriptor(slot: Slot, raw: &[u8]) -> Image {
    Image::new(
        slot,
        u32::try_from(raw.len()).unwrap(),
        Sha256::digest(raw).into(),
    )
    .unwrap()
}

pub(super) fn image(slot: Slot, pattern: u8, len: usize) -> Vec<u8> {
    let mut raw = vec![pattern; len];
    raw[..4].copy_from_slice(&0x2000_8000_u32.to_le_bytes());
    raw[4..8].copy_from_slice(&(slot.xip_address() + 321).to_le_bytes());
    raw
}
