//! Verify the display asset arena before publishing a PSRAM read source.

use core::{ops::Range, slice};
use fr8029dp_chip::psram::{Controller, Error, Limit, Psram, Retention, Wake};

use super::PsramSource;
use crate::psram_probe::{RetentionLayoutError, RetentionProbe};

/// Board layout for one contiguous display asset region and two retention words.
///
/// The board reserves the entire region and both words on its exclusive QSPI1
/// owner. Individual images and fonts may address separate offsets within it.
#[derive(Clone, Debug)]
pub struct AssetLayout {
    range: Range<usize>,
    retention: RetentionProbe,
}

impl AssetLayout {
    /// Validate the asset extent and that neither retention word can overwrite it.
    /// # Errors
    /// Rejects empty, reversed or out-of-bounds ranges and invalid retention words.
    pub const fn new(
        range: Range<usize>,
        retention_offsets: [usize; 2],
    ) -> Result<Self, RetentionLayoutError> {
        if range.start >= range.end {
            return Err(RetentionLayoutError::ProtectedRange);
        }
        match RetentionProbe::new(retention_offsets, slice::from_ref(&range)) {
            Ok(retention) => Ok(Self { range, retention }),
            Err(error) => Err(error),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Cold,
    Loading(usize),
    Verifying(usize),
    Ready,
    Sleeping,
}

/// Owns QSPI1 and makes the display asset region readable only after verification.
///
/// The caller loads bounded sequential chunks from its authoritative source.
/// Each chunk is read back before it extends the verified prefix. Failed
/// access or lost retention requires a cold reload starting at offset zero.
#[derive(Debug)]
pub struct PsramAssets<C> {
    ram: Psram<C>,
    layout: AssetLayout,
    state: State,
}

impl<C: Controller> PsramAssets<C> {
    /// Take exclusive ownership of QSPI1 before initialization, without hardware I/O.
    #[must_use]
    pub const fn new(controller: C, layout: AssetLayout) -> Self {
        Self {
            ram: Psram::new(controller),
            layout,
            state: State::Cold,
        }
    }

    /// Cold-start the memory and restart loading at byte zero.
    ///
    /// This invalidates existing assets. Keep the controller dedicated to
    /// reloadable data and give initialization a full radio window budget.
    /// # Errors
    /// A controller or calibration error leaves the asset region unavailable.
    pub fn start_reload(&mut self, limit: Limit) -> Result<(), Error<C::Error>> {
        self.invalidate();
        self.ram.cold_start(limit)?;
        self.state = State::Loading(0);
        Ok(())
    }

    /// Write and verify the next chunk, then return the loaded prefix length.
    /// Write and readback share the caller's deadline and poll allowance.
    ///
    /// # Errors
    /// An invalid offset or length is rejected before I/O. A transfer error or
    /// readback mismatch revokes the entire load and requires [Self::start_reload].
    pub fn write_next(
        &mut self,
        offset: usize,
        data: &[u8],
        limit: Limit,
    ) -> Result<usize, Error<C::Error>> {
        self.check_next(offset, data, limit, true)
    }

    /// Compare the next retained chunk with the authoritative asset bytes.
    ///
    /// Start at offset zero after [Self::wake_for_verification]. Each call
    /// shares one deadline and poll allowance across its reads. The region
    /// becomes readable after the final byte matches. The byte source must
    /// remain stable throughout the verification.
    ///
    /// # Errors
    /// Rejects wrong state or noncontiguous/out-of-bounds chunks before I/O.
    /// A failed read or mismatch closes access until [Self::start_reload].
    pub fn verify_next(
        &mut self,
        offset: usize,
        expected: &[u8],
        limit: Limit,
    ) -> Result<usize, Error<C::Error>> {
        self.check_next(offset, expected, limit, false)
    }

    fn check_next(
        &mut self,
        offset: usize,
        data: &[u8],
        mut limit: Limit,
        write: bool,
    ) -> Result<usize, Error<C::Error>> {
        let prefix = match (self.state, write) {
            (State::Loading(prefix), true) | (State::Verifying(prefix), false) => prefix,
            _ => return Err(Error::Unavailable),
        };
        let length = self.layout.range.len();
        if offset != prefix || data.len() > length - prefix {
            return Err(Error::OutOfBounds);
        }

        let verified = (|| {
            let mut buffer = self.ram.buffer(self.layout.range.clone())?;
            if write {
                buffer.write_with_limit(offset, data, &mut limit)?;
            }
            let mut position = offset;
            let mut observed = [0; 4];
            for expected in data.chunks(observed.len()) {
                let chunk = &mut observed[..expected.len()];
                buffer.read_with_limit(position, chunk, &mut limit)?;
                if chunk != expected {
                    return Err(Error::ProbeMismatch);
                }
                position += chunk.len();
            }
            Ok(())
        })();
        if let Err(error) = verified {
            self.invalidate();
            return Err(error);
        }

        let end = offset + data.len();
        self.state = if end == length {
            State::Ready
        } else if write {
            State::Loading(end)
        } else {
            State::Verifying(end)
        };
        Ok(end)
    }

    /// Whether a renderer could borrow the complete region without touching QSPI1.
    ///
    /// A failed read revokes the underlying buffer, even if loading had completed.
    #[must_use]
    pub fn is_ready(&mut self) -> bool {
        self.state == State::Ready && self.ram.buffer(self.layout.range.clone()).is_ok()
    }

    /// Borrow the verified region for one bounded drawing operation.
    /// # Errors
    /// Incomplete reload or verification, clock gating or a revoked buffer prevents access.
    pub fn source(&mut self, limit: Limit) -> Result<PsramSource<'_, C>, Error<C::Error>> {
        if self.state != State::Ready {
            return Err(Error::Unavailable);
        }
        PsramSource::new(&mut self.ram, self.layout.range.clone(), limit)
    }

    /// Verify both retention words and gate PSRAM after the panel has slept.
    /// # Errors
    /// Requires a complete, readable region. A failed check or gate revokes it.
    pub fn prepare_sleep(&mut self, limit: Limit) -> Result<(), Error<C::Error>> {
        if !self.is_ready() {
            return Err(Error::Unavailable);
        }
        if let Err(error) = self.layout.retention.prepare(&mut self.ram, limit) {
            self.invalidate();
            return Err(error);
        }
        self.state = State::Sleeping;
        Ok(())
    }

    /// Republish the assets if power was kept and both retention words match.
    /// # Errors
    /// Requires a sleeping controller. A wake failure leaves it unavailable.
    /// A lost or unknown supply returns `ContentsLost` and requires a full reload.
    pub fn wake(&mut self, retention: Retention, limit: Limit) -> Result<Wake, Error<C::Error>> {
        self.resume(retention, limit, State::Ready)
    }

    /// Restore the controller and check the retention words before verifying assets.
    ///
    /// `Retained` means the retention words passed and [Self::verify_next] can
    /// start at offset zero. Rendering must wait until [Self::is_ready].
    ///
    /// # Errors
    /// Requires a sleeping controller. A wake failure or unknown supply leaves
    /// assets unavailable and requires a full reload.
    pub fn wake_for_verification(
        &mut self,
        retention: Retention,
        limit: Limit,
    ) -> Result<Wake, Error<C::Error>> {
        self.resume(retention, limit, State::Verifying(0))
    }

    fn resume(
        &mut self,
        retention: Retention,
        limit: Limit,
        retained_state: State,
    ) -> Result<Wake, Error<C::Error>> {
        if self.state != State::Sleeping {
            return Err(Error::Unavailable);
        }
        self.state = State::Cold;
        let restored = self
            .layout
            .retention
            .wake(&mut self.ram, retention, limit)?;
        if restored == Wake::Retained {
            self.state = retained_state;
        }
        Ok(restored)
    }

    fn invalidate(&mut self) {
        self.state = State::Cold;
        self.ram.invalidate_contents();
    }
}
