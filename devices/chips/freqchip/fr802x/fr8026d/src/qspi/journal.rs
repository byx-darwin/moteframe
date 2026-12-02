//! Board-layout codec for the common two-sector journal.
use super::ota::{BootState, BootStore, Error, Image, Medium};
use super::{Partition, SECTOR};
use moteframe_ota::journal::{self, Codec, Journal};

#[derive(Clone, Copy, Debug)]
struct SlotCodec([Partition; 2]);

impl SlotCodec {
    fn encode_image(image: Image, out: &mut [u8]) {
        out[..4].copy_from_slice(&image.area.start.to_le_bytes());
        out[4..8].copy_from_slice(&image.area.end.to_le_bytes());
        out[8..].copy_from_slice(&image.manifest);
    }

    fn decode_image(&self, src: &[u8]) -> Option<Image> {
        let start = u32::from_le_bytes(src[..4].try_into().ok()?);
        let end = u32::from_le_bytes(src[4..8].try_into().ok()?);
        let area = self
            .0
            .iter()
            .copied()
            .find(|area| area.range() == (start..end))?;
        Some(Image {
            area,
            manifest: src[8..].try_into().ok()?,
        })
    }
}

impl Codec for SlotCodec {
    type State = BootState;
    fn encode(&self, state: BootState, out: &mut [u8]) {
        let (phase, confirmed, trial) = match state {
            BootState::Stable(image) => (0, image, None),
            BootState::Pending { confirmed, trial } => (1, confirmed, Some(trial)),
            BootState::Attempted { confirmed, trial } => (2, confirmed, Some(trial)),
        };
        out.fill(0);
        out[..4].copy_from_slice(b"MF26");
        out[4] = 1;
        out[5] = phase;
        Self::encode_image(confirmed, &mut out[8..56]);
        if let Some(trial) = trial {
            Self::encode_image(trial, &mut out[56..]);
        }
    }

    fn decode(&self, src: &[u8]) -> Option<BootState> {
        if src.len() != 104 || &src[..5] != b"MF26\x01" || src[6..8] != [0; 2] {
            return None;
        }
        let confirmed = self.decode_image(&src[8..56])?;
        let state = match src[5] {
            0 if src[56..].iter().all(|b| *b == 0) => BootState::Stable(confirmed),
            1 => BootState::Pending {
                confirmed,
                trial: self.decode_image(&src[56..])?,
            },
            2 => BootState::Attempted {
                confirmed,
                trial: self.decode_image(&src[56..])?,
            },
            _ => return None,
        };
        state.checked().ok()
    }
}

struct Media<M>(M);
impl<M: Medium> journal::Medium for Media<M> {
    type Error = Error;
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.0.read(offset, bytes)
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.0.program(offset, bytes)
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.0.erase(offset)
    }
}

/// Boot-state persistence on two explicitly granted P25Q80 erase sectors.
/// Reopening and loading are read-only, including after an interrupted write.
/// Call [`Self::provision`] once as a local manufacturing/recovery operation.
pub struct JournalStore<M> {
    media: Media<M>,
    slots: [Partition; 2],
    journal: Journal<SlotCodec, 112>,
}

fn map_error(error: journal::Error<Error>) -> Error {
    match error {
        journal::Error::Medium(error) => error,
        journal::Error::Stale => Error::Pending,
        journal::Error::Verify => Error::Media,
        journal::Error::Conflict | journal::Error::Dirty => Error::Invalid,
    }
}

impl<M: Medium> JournalStore<M> {
    /// Bind two bootable application windows and two journal sectors. Their
    /// physical ranges must all be disjoint and prevalidated against reservations.
    ///
    /// # Errors
    /// Rejects non-sector journals, overlapping grants or invalid addresses.
    pub fn new(media: M, slots: [Partition; 2], sectors: [Partition; 2]) -> Result<Self, Error> {
        let all = [slots[0], slots[1], sectors[0], sectors[1]];
        if sectors.iter().any(|s| s.end - s.start != SECTOR as u32)
            || all
                .iter()
                .enumerate()
                .any(|(i, a)| all[..i].iter().any(|b| a.start < b.end && b.start < a.end))
        {
            return Err(Error::Invalid);
        }
        let journal = Journal::new(sectors[0].start, sectors[1].start, SlotCodec(slots))
            .ok_or(Error::Invalid)?;
        Ok(Self {
            media: Media(media),
            slots,
            journal,
        })
    }

    fn check_state(&self, state: BootState) -> Result<(), Error> {
        state.checked()?;
        let (confirmed, candidate) = match state {
            BootState::Stable(image) => (image, None),
            BootState::Pending { confirmed, trial } | BootState::Attempted { confirmed, trial } => {
                (confirmed, Some(trial))
            }
        };
        if !self.slots.contains(&confirmed.area)
            || candidate.is_some_and(|image| !self.slots.contains(&image.area))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    /// Establish an independently authenticated, readback-verified initial
    /// application on two blank sectors. The board authorizes provisioning.
    ///
    /// # Errors
    /// Refuses used, dirty or ambiguous sectors and incompatible descriptors.
    pub fn provision(&mut self, verified: Image) -> Result<(), Error> {
        let state = BootState::Stable(verified);
        self.check_state(state)?;
        self.journal
            .append(&mut self.media, None, state)
            .map_err(map_error)?;
        Ok(())
    }
}

impl<M: Medium> BootStore for JournalStore<M> {
    fn load(&mut self) -> Result<BootState, Error> {
        self.journal
            .load(&mut self.media)
            .map_err(map_error)?
            .map(|record| record.state)
            .ok_or(Error::Invalid)
    }
    fn replace(&mut self, expected: BootState, next: BootState) -> Result<(), Error> {
        self.check_state(next)?;
        let record = self
            .journal
            .load(&mut self.media)
            .map_err(map_error)?
            .ok_or(Error::Invalid)?;
        if record.state != expected {
            return Err(Error::Pending);
        }
        self.journal
            .append(&mut self.media, Some(record), next)
            .map_err(map_error)?;
        Ok(())
    }
}

/// Two independently checked hardware grants on the same exclusively owned
/// QSPI0. Each access is routed to its matching journal sector.
#[cfg(target_arch = "arm")]
pub struct JournalFlash<'a>(pub [super::PartitionFlash<'a>; 2]);

#[cfg(target_arch = "arm")]
impl JournalFlash<'_> {
    fn with_sector<T>(
        &mut self,
        offset: u32,
        action: impl FnOnce(&mut super::PartitionFlash<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let region = self
            .0
            .iter_mut()
            .find(|s| s.partition().range().contains(&offset))
            .ok_or(Error::Invalid)?;
        action(region)
    }
}

#[cfg(target_arch = "arm")]
impl Medium for JournalFlash<'_> {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        self.with_sector(offset, |s| Medium::read(s, offset, bytes))
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.with_sector(offset, |s| Medium::program(s, offset, bytes))
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        self.with_sector(offset, |s| Medium::erase(s, offset))
    }
}
