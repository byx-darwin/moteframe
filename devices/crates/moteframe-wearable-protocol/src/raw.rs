//! Separately authorized factory optical samples on the data characteristic (§15).
use crate::{Status, crc8};
/// One physical reading. Pulse is beats/minute, amplitude is a raw device count.
#[derive(Clone, Copy)]
pub struct RawSample {
    /// Skin contact at sample time.
    pub contact: bool,
    /// Pulse in beats/minute.
    pub pulse: u16,
    /// Sensor-specific bar amplitude.
    pub amplitude: u16,
}
impl core::fmt::Debug for RawSample {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RawSample").finish_non_exhaustive()
    }
}
/// Connection-local factory stream. Repeated start is idempotent.
#[derive(Debug, Default)]
pub struct RawStream {
    active: bool,
    sequence: u16,
}
impl RawStream {
    /// Enable only after authenticating the App, granting factory access and subscribing to data.
    /// # Errors
    /// Denies unauthorized use; enabling without data notifications returns Unavailable.
    pub fn set_enabled(
        &mut self,
        enable: bool,
        authorized: bool,
        subscribed: bool,
    ) -> Result<(), Status> {
        if !authorized {
            *self = Self::default();
            return Err(Status::Forbidden);
        }
        if enable && !subscribed {
            *self = Self::default();
            return Err(Status::Unavailable);
        }
        if enable && !self.active {
            self.sequence = 0;
        }
        self.active = enable;
        Ok(())
    }
    /// Deliver a batch after rechecking the grant and subscription. Sequence advances
    /// only upon successful enqueue to this connection. A new stream starts at zero.
    /// # Errors
    /// Returns Forbidden when stopped/revoked, Format on invalid size, or the transport error.
    pub fn send(
        &mut self,
        authorized_and_subscribed: bool,
        limit: u16,
        samples: &[RawSample],
        enqueue: impl FnOnce(&[u8]) -> Result<(), Status>,
    ) -> Result<(), Status> {
        if !authorized_and_subscribed || !self.active {
            *self = Self::default();
            return Err(Status::Forbidden);
        }
        let count = u8::try_from(samples.len()).map_err(|_| Status::Format)?;
        let end = 5 + 5 * usize::from(count);
        if count == 0 || end + 1 > usize::from(limit.min(244)) {
            return Err(Status::Format);
        }
        let mut buf = [0; 244];
        buf[..2].copy_from_slice(&[3, 0x84]);
        buf[2..4].copy_from_slice(&self.sequence.to_le_bytes());
        buf[4] = count;
        for (out, s) in buf[5..end].as_chunks_mut::<5>().0.iter_mut().zip(samples) {
            out[0] = u8::from(s.contact);
            out[1..3].copy_from_slice(&s.pulse.to_le_bytes());
            out[3..5].copy_from_slice(&s.amplitude.to_le_bytes());
        }
        buf[end] = crc8(&buf[..end]);
        enqueue(&buf[..=end])?;
        self.sequence = self.sequence.wrapping_add(u16::from(count));
        Ok(())
    }
    /// Whether this connection currently requests samples.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }
}

/// Verified zero-copy optical batch from a factory data notification. Sequence
/// wraps at 65536 and allows consumers to detect dropped samples.
pub struct RawBatch<'a> {
    /// Sequence number of the first sample in this batch.
    pub first: u16,
    data: &'a [u8],
}
impl core::fmt::Debug for RawBatch<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RawBatch")
            .field("count", &(self.data.len() / 5))
            .finish_non_exhaustive()
    }
}
impl<'a> RawBatch<'a> {
    pub(crate) fn decode(value: &'a [u8], limit: u16) -> Result<Self, Status> {
        let (&check, body) = value.split_last().ok_or(Status::Format)?;
        if value.len() > usize::from(limit.min(244))
            || body.get(..2) != Some(&[3, 0x84])
            || crc8(body) != check
        {
            return Err(Status::Format);
        }
        crate::business::validate_event(3, 0x84, &body[2..])?;
        Ok(Self {
            first: u16::from_le_bytes([body[2], body[3]]),
            data: &body[5..],
        })
    }
    /// Return exactly the samples represented by the verified count and length.
    pub fn samples(&self) -> impl ExactSizeIterator<Item = RawSample> + '_ {
        self.data.as_chunks::<5>().0.iter().map(|data| RawSample {
            contact: data[0] == 1,
            pulse: u16::from_le_bytes([data[1], data[2]]),
            amplitude: u16::from_le_bytes([data[3], data[4]]),
        })
    }
}
