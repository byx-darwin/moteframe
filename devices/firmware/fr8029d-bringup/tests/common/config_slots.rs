//! Test-only partition adapter shared by configuration and MIC1 handoff tests.
use super::Nor;
use fr8029d_bringup::{boot_policy::Slot, qspi_config::Partition};
use moteframe_storage::write::{Slot as Bank, SlotRegion};

pub(super) struct Slots<'a> {
    pub(super) nor: &'a mut Nor,
    pub(super) request: Option<&'a mut dyn FnMut()>,
}

impl SlotRegion<256> for Slots<'_> {
    type Error = ();

    fn slot_bytes(&self) -> usize {
        4096
    }
    fn ready(&mut self) -> Result<(), ()> {
        Ok(())
    }

    fn read(&mut self, bank: Bank, offset: usize, out: &mut [u8]) -> Result<(), ()> {
        let start = Partition::layout_v1()
            .address(bank, offset, out.len())
            .unwrap() as usize;
        out.copy_from_slice(&self.nor.bytes[start..start + out.len()]);
        Ok(())
    }

    fn prepare(&mut self, bank: Bank) -> Result<(), ()> {
        self.nor
            .erase(Partition::layout_v1().address(bank, 0, 4096).unwrap());
        Ok(())
    }

    fn program_page(&mut self, bank: Bank, offset: usize, page: &[u8; 256]) -> Result<(), ()> {
        if let Some(request) = self.request.take() {
            request();
        }
        self.nor.program(
            Partition::layout_v1()
                .address(bank, offset, page.len())
                .unwrap(),
            page,
        );
        Ok(())
    }
}

/// Both handoffs cancel after 17 complete pages plus a volatile 148-byte tail.
pub(super) const DOWNLOAD_BYTES: usize = 4500;

pub(super) struct CancelledDownload {
    expected: Vec<u8>,
    erases: usize,
    writes: usize,
}

impl CancelledDownload {
    pub(super) fn before(nor: &Nor, candidate: &[u8]) -> Self {
        let mut expected = nor.bytes.clone();
        let start = Slot::B.physical_range().start as usize;
        let programmed = DOWNLOAD_BYTES / 256 * 256;
        expected[start..start + 8192].fill(0xff);
        expected[start..start + programmed].copy_from_slice(&candidate[..programmed]);
        Self {
            expected,
            erases: nor.erases.len(),
            writes: nor.writes,
        }
    }

    pub(super) fn check(&self, nor: &Nor) {
        let start = Slot::B.physical_range().start;
        assert_eq!(&nor.erases[self.erases..], &[start, start + 4096]);
        assert_eq!(nor.writes - self.writes, 17);
        assert!(
            nor.bytes == self.expected,
            "cancel must preserve all complete pages and discard the partial page"
        );
    }
}
