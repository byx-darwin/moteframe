use super::{Error, Medium, crc_update};
use sha2::{Digest, Sha256};

/// Incremental SHA-256 and IEEE CRC-32 for one scan of a pinned raw image.
/// A board can include extra erased padding in its readback and check it separately.
#[derive(Debug)]
pub struct ImageScan {
    offset: u32,
    hash: Sha256,
    crc: u32,
}

impl Default for ImageScan {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageScan {
    /// Start at byte zero.
    #[must_use]
    pub fn new() -> Self {
        Self {
            offset: 0,
            hash: Sha256::new(),
            crc: u32::MAX,
        }
    }

    /// Relative offset of the next page, including any padding examined so far.
    #[must_use]
    pub const fn offset(&self) -> u32 {
        self.offset
    }

    /// Read and checksum one page's image bytes. Return the count of image bytes
    /// so the adapter can inspect vectors and enforce its erased-padding contract.
    ///
    /// # Errors
    /// Returns an error if the supplied page or physical range cannot be represented
    /// or the underlying read fails.
    pub fn read_page<const PAGE: usize>(
        &mut self,
        medium: &mut impl Medium,
        start: u32,
        length: u32,
        page: &mut [u8; PAGE],
    ) -> Result<usize, Error> {
        let bytes = u32::try_from(PAGE).map_err(|_| Error::Invalid)?;
        let next = self
            .offset
            .checked_add(bytes)
            .filter(|_| bytes != 0)
            .ok_or(Error::Invalid)?;
        start.checked_add(next).ok_or(Error::Invalid)?;
        medium.read(start + self.offset, page)?;
        let used = length.saturating_sub(self.offset).min(bytes) as usize;
        self.hash.update(&page[..used]);
        self.crc = crc_update(self.crc, &page[..used]);
        self.offset = next;
        Ok(used)
    }

    /// Consume the accumulated hash and return the finalized CRC-32.
    /// The caller supplies the trusted digest and independently checks scan length.
    ///
    /// # Errors
    /// Returns an error if the scanned payload does not match the pinned SHA-256.
    pub fn verify(&mut self, sha256: &[u8]) -> Result<u32, Error> {
        if core::mem::take(&mut self.hash).finalize()[..] != *sha256 {
            return Err(Error::Invalid);
        }
        Ok(!self.crc)
    }
}

/// Encode the raw length, IEEE CRC-32 and SHA-256 of a board-approved payload.
#[must_use]
pub fn manifest(raw: &[u8]) -> Option<[u8; 40]> {
    let mut bytes = [0; 40];
    bytes[..4].copy_from_slice(&u32::try_from(raw.len()).ok()?.to_le_bytes());
    bytes[4..8].copy_from_slice(&(!crc_update(u32::MAX, raw)).to_le_bytes());
    bytes[8..].copy_from_slice(&Sha256::digest(raw));
    Some(bytes)
}
