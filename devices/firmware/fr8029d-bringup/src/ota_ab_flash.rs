//! Hardware ranges for a layout-v2 BLE OTA session.
use fr8029d_chip::qspi::{Error as QspiError, PAGE, QspiFlash, SECTOR};

use crate::{
    boot_hardware::{JournalFlash, stall, with_flash_vectors},
    boot_journal,
    boot_policy::Slot,
    ota::{Error, Medium},
};

/// Exclusive OTA access to the inactive slot and the boot journal.
#[derive(Debug)]
pub struct SlotFlash {
    target: Slot,
    flash: Option<QspiFlash>,
}

impl SlotFlash {
    /// Reserve the inactive application slot for the board's BLE foreground.
    ///
    /// # Safety
    /// The caller supplies the executing slot and owns all Flash/cache changes
    /// when the receiver is invoked. The board must finish startup confirmation
    /// before handling OTA frames and exclude DMA, debugger and other access to
    /// XIP during Flash operations. Startup must copy SRAM commands.
    #[must_use]
    pub const unsafe fn new(running: Slot) -> Self {
        Self {
            target: match running {
                Slot::A => Slot::B,
                Slot::B => Slot::A,
            },
            // Claim at the first request, after the board confirms its slot.
            flash: None,
        }
    }

    fn contains(&self, offset: u32, count: usize) -> bool {
        let range = self.target.physical_range();
        range.contains(&offset) && count <= (range.end - offset) as usize
    }

    fn access<T>(
        &mut self,
        operation: impl FnOnce(&mut QspiFlash) -> Result<T, QspiError>,
    ) -> Result<T, Error> {
        // SAFETY: The board reserves this window for the OTA foreground.
        // QspiFlash returns only once XIP and protection have been restored.
        let result = unsafe {
            with_flash_vectors(|| {
                if self.flash.is_none() {
                    self.flash = Some(QspiFlash::claim(stall)?);
                }
                operation(self.flash.as_mut().ok_or(QspiError::Profile)?)
            })
        };
        result.map_err(|error| match error {
            QspiError::Bounds => Error::Invalid,
            _ => Error::Media,
        })
    }
}

impl Medium for SlotFlash {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        if !self.contains(offset, bytes.len()) {
            return Err(Error::Invalid);
        }
        self.access(|flash| flash.read(offset, bytes))
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        if !(offset as usize).is_multiple_of(SECTOR) || !self.contains(offset, SECTOR) {
            return Err(Error::Invalid);
        }
        self.access(|flash| flash.erase_sector(offset))
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        if !(offset as usize).is_multiple_of(PAGE)
            || bytes.len() != PAGE
            || !self.contains(offset, bytes.len())
        {
            return Err(Error::Invalid);
        }
        self.access(|flash| flash.program(offset, bytes))
    }
}

impl boot_journal::Medium for SlotFlash {
    type Error = Error;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.access(|flash| boot_journal::Medium::read(&mut JournalFlash(flash), offset, bytes))
    }

    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.access(|flash| boot_journal::Medium::erase(&mut JournalFlash(flash), offset))
    }

    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.access(|flash| boot_journal::Medium::program(&mut JournalFlash(flash), offset, bytes))
    }
}

#[cfg(feature = "ble-ab-maintenance")]
impl crate::ota_roles::ab::AbMedium for SlotFlash {
    fn check_idle_protection(&mut self) -> Result<(), Error> {
        self.access(QspiFlash::ready)
    }
}
