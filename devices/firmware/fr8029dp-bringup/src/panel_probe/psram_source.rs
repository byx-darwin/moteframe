//! Read-only display assets in a caller-populated PSRAM range.

use core::ops::Range;
use fr8029dp_chip::psram::{Buffer, Controller, Error, Limit, Psram};
use moteframe_core::ReadAt;

/// Borrows populated PSRAM for one bounded drawing segment.
///
/// All reads share the same absolute deadline and poll allowance. Release this
/// source before changing PSRAM state. On a read error discard the segment
/// scratch without sending pixels. Rebuild the source contents after cold
/// recovery before creating another source.
#[derive(Debug)]
pub struct PsramSource<'a, C> {
    buffer: Buffer<'a, C>,
    capacity: u32,
    limit: Limit,
}

impl<'a, C: Controller> PsramSource<'a, C> {
    /// Select an immutable asset range relative to the first usable PSRAM byte.
    /// The caller must have initialized the selected contents.
    /// # Errors
    /// Rejects a range outside usable memory or inaccessible PSRAM.
    pub fn new(
        ram: &'a mut Psram<C>,
        range: Range<usize>,
        limit: Limit,
    ) -> Result<Self, Error<C::Error>> {
        let capacity = u32::try_from(range.len()).map_err(|_| Error::OutOfBounds)?;
        let buffer = ram.buffer(range)?;
        Ok(Self {
            buffer,
            capacity,
            limit,
        })
    }
}

impl<C: Controller> ReadAt for PsramSource<'_, C> {
    type Error = Error<C::Error>;

    fn capacity(&self) -> u32 {
        self.capacity
    }

    fn read_exact(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Self::Error> {
        let offset = usize::try_from(offset).map_err(|_| Error::OutOfBounds)?;
        self.buffer.read_with_limit(offset, out, &mut self.limit)
    }
}
