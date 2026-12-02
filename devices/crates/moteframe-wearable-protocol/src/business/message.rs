//! One notification assembly per connection. Dropping the connection discards it.
use super::Status;

/// Product-side short alert and complete UTF-8 field delivery.
pub trait NotificationSink {
    /// Trigger the short alert once. An error must leave the product unchanged.
    ///
    /// # Errors
    /// Return a product status if the alert cannot be accepted.
    fn open(&mut self, id: u16, kind: u8) -> Result<(), Status>;
    /// Publish all complete text fields. An error permits a retry.
    ///
    /// # Errors
    /// Return a product status if publication fails.
    fn finish(&mut self, id: u16, fields: &NotificationFields) -> Result<(), Status>;
}

#[derive(Clone, Copy, Default)]
struct Progress {
    total: u16,
    received: u16,
}
/// Complete UTF-8 fields are exposed to the product only when closing a notification.
pub struct NotificationFields {
    bytes: [u8; 368],
    progress: [Progress; 4],
}
impl Default for NotificationFields {
    fn default() -> Self {
        Self {
            bytes: [0; 368],
            progress: [Progress::default(); 4],
        }
    }
}
fn bounds(field: u8) -> Option<(usize, usize)> {
    match field {
        1 => Some((0, 48)),
        2 => Some((48, 32)),
        3 => Some((80, 48)),
        4 => Some((128, 240)),
        _ => None,
    }
}
pub(super) fn check_fragment(
    id: u16,
    field: u8,
    total: u16,
    offset: u16,
    data: &[u8],
) -> Result<usize, Status> {
    let (base, capacity) = bounds(field).ok_or(Status::Format)?;
    if id == 0
        || total == 0
        || usize::from(total) > capacity
        || data.is_empty()
        || data.len() > 10
        || usize::from(offset) + data.len() > usize::from(total)
    {
        return Err(Status::Format);
    }
    Ok(base)
}
impl NotificationFields {
    /// Read a complete text field by its protocol identifier (1–4).
    #[must_use]
    pub fn field(&self, id: u8) -> Option<&str> {
        let (start, _) = bounds(id)?;
        let progress = self.progress[usize::from(id - 1)];
        if progress.total == 0 || progress.received != progress.total {
            return None;
        }
        core::str::from_utf8(&self.bytes[start..start + usize::from(progress.total)]).ok()
    }
    fn complete(&self) -> bool {
        self.progress.iter().all(|p| p.received == p.total)
    }
}
#[derive(Clone, Copy)]
struct ActiveNotification {
    id: u16,
    kind: u8,
    enabled: bool,
}
#[derive(Default)]
/// Active notification and last closed identifier for one connection.
pub struct NotificationState {
    active: Option<ActiveNotification>,
    last_closed: Option<u16>,
    fields: NotificationFields,
}
impl NotificationState {
    /// Release partial fields and reset notification numbering on disconnect.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn needs_open(&self, id: u16, kind: u8) -> Result<bool, Status> {
        if id == 0 || kind > 2 {
            return Err(Status::Format);
        }
        if self.active.is_some_and(|a| (a.id, a.kind) == (id, kind)) {
            return Ok(false);
        }
        if self.active.is_some() || self.last_closed.is_some_and(|last| id <= last) {
            return Err(Status::Conflict);
        }
        Ok(true)
    }
    /// Open an assembler for this type. Only an enabled type notifies the product
    /// sink. Duplicate opens preserve the original decision without a second alert.
    ///
    /// # Errors
    /// Returns a format or state conflict for an invalid number/type or a busy assembler.
    pub fn open(
        &mut self,
        id: u16,
        kind: u8,
        enabled: bool,
        sink: &mut dyn NotificationSink,
    ) -> Result<(), Status> {
        if !self.needs_open(id, kind)? {
            return Ok(());
        }
        if enabled {
            sink.open(id, kind)?;
        }
        self.fields = NotificationFields::default();
        self.active = Some(ActiveNotification { id, kind, enabled });
        Ok(())
    }
    /// Accept up to ten bytes and return the next expected offset.
    ///
    /// # Errors
    /// Checks size limits, offsets, overlap and final UTF-8. Invalid UTF-8 discards only the affected field.
    pub fn fragment(
        &mut self,
        id: u16,
        field: u8,
        total: u16,
        offset: u16,
        data: &[u8],
    ) -> Result<u16, Status> {
        let base = check_fragment(id, field, total, offset, data)?;
        if self.active.map(|a| a.id) != Some(id) {
            return Err(Status::Conflict);
        }
        let progress = &mut self.fields.progress[usize::from(field - 1)];
        if (progress.total != 0 && total != progress.total) || offset > progress.received {
            return Err(Status::Conflict);
        }
        let overlap = core::cmp::min(usize::from(progress.received - offset), data.len());
        let start = base + usize::from(offset);
        if self.fields.bytes[start..start + overlap] != data[..overlap] {
            return Err(Status::Conflict);
        }
        self.fields.bytes[start + overlap..start + data.len()].copy_from_slice(&data[overlap..]);
        progress.total = total;
        progress.received = progress
            .received
            .max(offset + u16::try_from(data.len()).map_err(|_| Status::Format)?);
        if progress.received == total
            && core::str::from_utf8(&self.fields.bytes[base..base + usize::from(total)]).is_err()
        {
            *progress = Progress::default();
            return Err(Status::Format);
        }
        Ok(progress.received)
    }
    /// Publish complete text for enabled types and release the active notification.
    ///
    /// # Errors
    /// Rejects incomplete fields and unrelated numbers, or propagates product delivery errors.
    pub fn close(&mut self, id: u16, sink: &mut dyn NotificationSink) -> Result<(), Status> {
        if id == 0 {
            return Err(Status::Format);
        }
        if self.last_closed == Some(id) {
            return Ok(());
        }
        let active = self.active.filter(|a| a.id == id).ok_or(Status::Conflict)?;
        if !self.fields.complete() {
            return Err(Status::Conflict);
        }
        if active.enabled {
            sink.finish(id, &self.fields)?;
        }
        self.active = None;
        self.last_closed = Some(id);
        self.fields = NotificationFields::default();
        Ok(())
    }
}

impl core::fmt::Debug for NotificationFields {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NotificationFields")
            .field("complete", &self.complete())
            .finish_non_exhaustive()
    }
}
impl core::fmt::Debug for NotificationState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("NotificationState")
            .field("active", &self.active.is_some())
            .finish_non_exhaustive()
    }
}
