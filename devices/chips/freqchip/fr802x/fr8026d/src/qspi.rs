//! FR8026D QSPI0 access to a board-owned partition of a positively identified
//! P25Q80 (85 60 14, 1 MiB). The board supplies the physical partition map.
use core::ops::Range;
pub use fr802x_common::qspi::{CAPACITY, PAGE, SECTOR};

/// NOR, controller or partition precondition failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Invalid or conflicting physical range, transfer length or SRAM address.
    Bounds,
    /// NOR, controller or SRAM command profile did not match.
    Profile,
    /// Indeterminate controller or protection state.
    Protection,
    /// The requested data or erased state was not recovered on readback.
    Verify,
}

/// Sector-aligned permission for one physical range in the qualified P25Q80.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Partition {
    start: u32,
    end: u32,
}

impl Partition {
    /// Validate the granted area against all board-reserved ROM, calibration,
    /// boot, active application, persistent data and other owners' ranges.
    /// The caller obtains both lists from its board layout.
    ///
    /// # Errors
    /// Rejects empty, overlapping, unaligned or out-of-device grants, and
    /// malformed reservations. Reservations may cover partial sectors.
    pub fn new(area: Range<u32>, reserved: &[Range<u32>]) -> Result<Self, Error> {
        if area.is_empty()
            || area.end > CAPACITY
            || !area.start.is_multiple_of(SECTOR as u32)
            || !area.end.is_multiple_of(SECTOR as u32)
            || reserved.iter().any(|r| {
                r.is_empty() || r.end > CAPACITY || (area.start < r.end && r.start < area.end)
            })
        {
            return Err(Error::Bounds);
        }
        Ok(Self {
            start: area.start,
            end: area.end,
        })
    }

    /// Physical offsets belonging to this grant.
    #[must_use]
    pub const fn range(self) -> Range<u32> {
        self.start..self.end
    }

    /// # Errors
    /// Returns a bounds error for a read outside the granted bytes.
    pub fn check_read(self, offset: u32, len: usize) -> Result<(), Error> {
        if offset < self.start || offset > self.end || len > (self.end - offset) as usize {
            return Err(Error::Bounds);
        }
        Ok(())
    }

    /// Convert a physical offset into its checked, end-exclusive CPU XIP byte span.
    /// # Errors
    /// Rejects spans outside this board grant. Mapping requires a qualified NOR owner.
    pub fn mapped_range(self, offset: u32, len: usize) -> Result<Range<usize>, Error> {
        self.check_read(offset, len)?;
        let start = fr802x_common::qspi::XIP_BASE + offset as usize;
        Ok(start..start + len)
    }

    /// # Errors
    /// Rejects an unaligned or partially granted sector.
    pub fn check_erase(self, offset: u32) -> Result<(), Error> {
        if !offset.is_multiple_of(SECTOR as u32) {
            return Err(Error::Bounds);
        }
        self.check_read(offset, SECTOR)
    }

    /// # Errors
    /// Rejects empty programs, page crossings and spans outside the grant.
    pub fn check_program(self, offset: u32, len: usize) -> Result<(), Error> {
        if len == 0 || len > PAGE - (offset as usize % PAGE) {
            return Err(Error::Bounds);
        }
        self.check_read(offset, len)
    }
}

#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(target_arch = "arm")]
pub use hardware::{MappedPartition, P25Q80, PartitionFlash};

#[cfg(feature = "ota")]
mod boot;
#[cfg(feature = "ota")]
mod journal;
#[cfg(feature = "ota")]
pub mod ota;
