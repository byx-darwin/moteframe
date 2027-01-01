//! Two 4 KiB power-loss-tolerant boot journal sectors. A generation, board-coded
//! state and CRC occupy the first page. A second page commits a copy of that
//! CRC and a tag only after readback of the complete body.
use crate::crc_update;
use core::ops::Range;

pub(crate) const COMMIT_OFFSET: u32 = 256;
pub(crate) const COMMIT_BYTES: usize = 8;
pub(crate) const COMMIT_TAG: [u8; 4] = *b"MFJC";

/// Exclusive access to the journal sectors in physical NOR flash.
pub trait Medium {
    /// A failed flash operation.
    type Error;

    /// Read the requested bytes from flash.
    ///
    /// # Errors
    /// Returns the medium's error when the bytes could not be read.
    fn read(&mut self, address: u32, bytes: &mut [u8]) -> Result<(), Self::Error>;

    /// Erase the 4 KiB sector at the given sector-aligned address.
    ///
    /// # Errors
    /// Returns the medium's error when an erase fails.
    fn erase(&mut self, address: u32) -> Result<(), Self::Error>;

    /// Program consecutive bytes within one 256-byte page.
    ///
    /// # Errors
    /// Returns the medium's error when a page program fails.
    fn program(&mut self, address: u32, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// A committed boot state with its journal generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<S> {
    /// Generation advanced by one for each append, wrapping at 32 bits.
    pub generation: u32,
    /// The boot state persisted by this generation.
    pub state: S,
}

/// A journal operation could not be completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    /// Flash access failed.
    Medium(E),
    /// Both records are committed and their ordering or contents disagree.
    Conflict,
    /// Programmed bytes remain in a journal with no valid record.
    Dirty,
    /// The expected record differs from the latest committed record.
    Stale,
    /// Readback disagrees with the requested erase or program.
    Verify,
}

/// Board-owned canonical representation of one boot state.
pub trait Codec: Copy {
    /// Decoded value compared for stale writes and commit verification.
    type State: Copy + Eq;
    /// Encode the state into the exact fixed-length payload provided by the journal.
    fn encode(&self, state: Self::State, out: &mut [u8]);
    /// Parse the canonical state and apply board-specific validation.
    fn decode(&self, payload: &[u8]) -> Option<Self::State>;
}

/// Validated physical sectors and the codec for a fixed journal body.
/// BODY includes the four-byte generation, payload and four-byte CRC.
#[derive(Debug)]
pub struct Journal<C, const BODY: usize> {
    sectors: [u32; 2],
    codec: C,
}

type LocatedRecord<S> = Option<(u32, Record<S>)>;

pub(crate) fn checksum(body: &[u8]) -> [u8; 4] {
    (!crc_update(u32::MAX, body)).to_le_bytes()
}

impl<C: Codec, const BODY: usize> Journal<C, BODY> {
    /// Construct a journal on two independent sector starts selected by the board.
    /// Board policy must also establish NOR capacity and partition ownership.
    #[must_use]
    pub const fn new(a: u32, b: u32, codec: C) -> Option<Self> {
        if BODY <= 8
            || BODY > COMMIT_OFFSET as usize
            || a == b
            || !a.is_multiple_of(4096)
            || !b.is_multiple_of(4096)
            || a.checked_add(4096).is_none()
            || b.checked_add(4096).is_none()
        {
            return None;
        }
        Some(Self {
            sectors: [a, b],
            codec,
        })
    }

    fn read_record<M: Medium>(
        &self,
        medium: &mut M,
        address: u32,
    ) -> Result<Option<Record<C::State>>, Error<M::Error>> {
        let mut body = [0; BODY];
        medium.read(address, &mut body).map_err(Error::Medium)?;
        let mut marker = [0; COMMIT_BYTES];
        medium
            .read(address + COMMIT_OFFSET, &mut marker)
            .map_err(Error::Medium)?;
        if marker[4..] != COMMIT_TAG
            || body[(BODY - 4)..] != marker[..4]
            || body[(BODY - 4)..] != checksum(&body[..(BODY - 4)])
        {
            return Ok(None);
        }
        let generation = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        Ok(self
            .codec
            .decode(&body[4..(BODY - 4)])
            .map(|state| Record { generation, state }))
    }

    fn is_erased<M: Medium>(medium: &mut M, sector: Range<u32>) -> Result<bool, Error<M::Error>> {
        let mut bytes = [0; 64];
        for address in sector.step_by(bytes.len()) {
            medium.read(address, &mut bytes).map_err(Error::Medium)?;
            if bytes.iter().any(|&byte| byte != u8::MAX) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn latest<M: Medium>(
        &self,
        medium: &mut M,
    ) -> Result<LocatedRecord<C::State>, Error<M::Error>> {
        let a = self.read_record(medium, self.sectors[0])?;
        let b = self.read_record(medium, self.sectors[1])?;
        match (a, b) {
            (Some(a), Some(b)) => match a.generation.wrapping_sub(b.generation) {
                0 if a == b => Ok(Some((self.sectors[0], a))),
                0 | 0x8000_0000 => Err(Error::Conflict),
                1..=0x7fff_ffff => Ok(Some((self.sectors[0], a))),
                _ => Ok(Some((self.sectors[1], b))),
            },
            (Some(a), None) => Ok(Some((self.sectors[0], a))),
            (None, Some(b)) => Ok(Some((self.sectors[1], b))),
            (None, None) => {
                if Self::is_erased(medium, self.sectors[0]..self.sectors[0] + 4096)?
                    && Self::is_erased(medium, self.sectors[1]..self.sectors[1] + 4096)?
                {
                    Ok(None)
                } else {
                    Err(Error::Dirty)
                }
            }
        }
    }

    /// Load the newest valid record, or return `None` for an erased journal.
    ///
    /// # Errors
    /// Returns an error for an unreadable medium, ambiguous ordering or a dirty
    /// journal with no valid record.
    pub fn load<M: Medium>(
        &self,
        medium: &mut M,
    ) -> Result<Option<Record<C::State>>, Error<M::Error>> {
        self.latest(medium)
            .map(|record| record.map(|(_, record)| record))
    }

    /// Commit `state` to the peer sector while preserving the newest record.
    ///
    /// Pass the latest loaded record as `expected`. Passing `None` explicitly
    /// initializes both erased sectors with a first record of generation 1.
    ///
    /// # Errors
    /// Returns an error for stale expectations, ambiguous ordering, dirty initial
    /// sectors, or failed flash operations and verification. If an error occurs
    /// during the commit write or final readback, reload to determine the result.
    pub fn append<M: Medium>(
        &self,
        medium: &mut M,
        expected: Option<Record<C::State>>,
        state: C::State,
    ) -> Result<Record<C::State>, Error<M::Error>> {
        let (address, generation) = match (self.latest(medium)?, expected) {
            (None, None) => (self.sectors[0], 1),
            (Some((active, current)), Some(expected)) if current == expected => {
                let peer = if active == self.sectors[0] {
                    self.sectors[1]..self.sectors[1] + 4096
                } else {
                    self.sectors[0]..self.sectors[0] + 4096
                };
                let address = peer.start;
                medium.erase(address).map_err(Error::Medium)?;
                if !Self::is_erased(medium, peer)? {
                    return Err(Error::Verify);
                }
                (address, current.generation.wrapping_add(1))
            }
            _ => return Err(Error::Stale),
        };

        let mut body = [0; BODY];
        body[..4].copy_from_slice(&generation.to_le_bytes());
        self.codec.encode(state, &mut body[4..(BODY - 4)]);
        let crc = checksum(&body[..(BODY - 4)]);
        body[(BODY - 4)..].copy_from_slice(&crc);
        medium.program(address, &body).map_err(Error::Medium)?;
        let mut readback = [0; BODY];
        medium.read(address, &mut readback).map_err(Error::Medium)?;
        if readback != body {
            return Err(Error::Verify);
        }

        let mut marker = [0; COMMIT_BYTES];
        marker[..4].copy_from_slice(&crc);
        marker[4..].copy_from_slice(&COMMIT_TAG);
        medium
            .program(address + COMMIT_OFFSET, &marker)
            .map_err(Error::Medium)?;
        let committed = Record { generation, state };
        if self.read_record(medium, address)? != Some(committed) {
            return Err(Error::Verify);
        }
        Ok(committed)
    }
}
