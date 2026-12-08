//! Signed A/B update policy for the FR8029DP candidate NOR layout.
//! This layer assumes one serialized NOR owner. Transport trust, the hardware
//! time budget, boot watchdog and the actual XIP handoff are board responsibilities.
mod boot;
pub mod wire;

use crate::ab_layout::{
    APP_OTA_DEVICE_OFFSET, APP_RELEASE_KEY_OFFSET, APP_UNIT_PROFILE_OFFSET,
    OTA_DEVICE_RECORD_BYTES, PAGE_BYTES, RELEASE_KEY_BYTES, SECTOR_BYTES, UNIT_PROFILE_BYTES,
    UpdateArea,
};
pub use boot::{
    BootError, BootTarget, WatchdogAction, confirm_boot, finish_boot_trial,
    finish_boot_trial_checked, prepare_boot, provision, select_boot, verify_central_handoff,
};
use boot::{JournalRecord, Proof, State, journal, read_image_step};
#[cfg(feature = "ab-tools")]
pub use boot::{inspect_confirmed_release, inspect_rollback};
use core::{
    marker::PhantomData,
    task::{Poll, ready},
};
use moteframe_ota::{
    Error, Geometry, ImageScan, Install, MaintenanceStatus, Medium, Receiver,
    release::{AdmissionError, Envelope, ReleaseManifest, ReleaseReceiver},
};
use p256::ecdsa::VerifyingKey;

const PAGE: usize = PAGE_BYTES as usize;
const ATT_VALUE: usize = 20;

/// Measured upper bounds supplied by the eventual board scheduler.
pub trait Timing: Geometry {
    /// Time for one page of image readback, hash and validation.
    const SCAN_US: u32;
    /// Time to read both journal records on a provisioned device.
    const JOURNAL_READ_US: u32;
    /// Time for a journal append, including erase, readback and commit.
    const JOURNAL_APPEND_US: u32;
}

/// Configuration a staged application must retain from the executing firmware.
#[derive(Clone, Copy)]
pub struct AppBinding<'a> {
    key: &'a [u8; RELEASE_KEY_BYTES],
    unit_profile: Option<&'a [u8; UNIT_PROFILE_BYTES]>,
    ota_device: Option<&'a [u8; OTA_DEVICE_RECORD_BYTES]>,
}

impl core::fmt::Debug for AppBinding<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AppBinding").finish_non_exhaustive()
    }
}

impl<'a> AppBinding<'a> {
    /// Pin the running release key and, where present, the linked unit startup profile.
    #[must_use]
    pub const fn new(
        key: &'a [u8; RELEASE_KEY_BYTES],
        unit_profile: Option<&'a [u8; UNIT_PROFILE_BYTES]>,
    ) -> Self {
        Self {
            key,
            unit_profile,
            ota_device: None,
        }
    }

    /// Require the candidate to preserve the executing firmware's linked OTA device record.
    #[must_use]
    pub const fn with_ota_device(mut self, device: &'a [u8; OTA_DEVICE_RECORD_BYTES]) -> Self {
        self.ota_device = Some(device);
        self
    }

    fn matches(self, second_page: &[u8; PAGE]) -> bool {
        const KEY: usize = APP_RELEASE_KEY_OFFSET - PAGE;
        const UNIT: usize = APP_UNIT_PROFILE_OFFSET - PAGE;
        const DEVICE: usize = APP_OTA_DEVICE_OFFSET - PAGE;
        second_page[KEY..KEY + RELEASE_KEY_BYTES] == self.key[..]
            && self
                .unit_profile
                .is_none_or(|profile| second_page[UNIT..UNIT + UNIT_PROFILE_BYTES] == profile[..])
            && self.ota_device.is_none_or(|device| {
                second_page[DEVICE..DEVICE + OTA_DEVICE_RECORD_BYTES] == device[..]
            })
    }
}

/// A release receiver with write access confined to the inactive application slot.
pub struct Session<'a, M, T> {
    inner: ReleaseReceiver<'a, SlotFlash<'a, M>, Staging<'a, T>, PAGE>,
    published: Option<Proof>,
    target_info: [u8; wire::TARGET_INFO_BYTES],
}

impl<M, T> core::fmt::Debug for Session<'_, M, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl<'a, M: Medium, T: Timing> Session<'a, M, T> {
    /// Begin maintenance on an already confirmed executing slot. Call in a
    /// maintenance window before accepting frames. All access to NOR must be
    /// serialized with this session. The caller supplies independently observed
    /// VTOR of a self-tested, confirmed image. A durable pending installation
    /// reopens read-only for FINISH replay of its signed envelope.
    ///
    /// # Errors
    /// Rejects unsupported timing, an attempted trial, a different executing slot,
    /// unreadable metadata or an invalid signature for the running image.
    pub fn open(media: &'a mut M, vtor: u32, key: &'a VerifyingKey) -> Result<Self, Error> {
        Self::open_with_binding(media, vtor, key, None)
    }

    /// Open maintenance with linked configuration pinned for FINISH and replay.
    /// Derive the binding and verifying key from the executing image.
    ///
    /// # Errors
    /// Applies the same checks when opening as [Self::open].
    pub fn open_with_binding(
        media: &'a mut M,
        vtor: u32,
        key: &'a VerifyingKey,
        binding: Option<AppBinding<'a>>,
    ) -> Result<Self, Error> {
        if T::ERASE_BYTES != SECTOR_BYTES
            || T::CHECKPOINT_BYTES != SECTOR_BYTES
            || T::ERASED != u8::MAX
            || T::ERASE_US == 0
            || T::PROGRAM_US == 0
            || T::SCAN_US == 0
            || T::JOURNAL_READ_US == 0
            || T::JOURNAL_APPEND_US == 0
        {
            return Err(Error::Invalid);
        }
        let record = boot::load(media)?;
        let (current, published) = match record.state {
            State::Stable(current) => (current, None),
            State::Pending { confirmed, trial } => (confirmed, Some(trial)),
            State::Attempted { .. } => return Err(Error::Pending),
        };
        if current.slot().xip_start() != vtor {
            return Err(Error::Invalid);
        }
        current.verify(key)?;
        let area = UpdateArea::from_confirmed(current.slot());
        let medium = SlotFlash { media, area };
        let policy = boot::policy(area.slot(), current.runtime(), current.sequence());
        let install = Staging {
            baseline: record,
            binding,
            candidate: None,
            started: false,
            scan: None,
            verified: false,
            timing: PhantomData,
        };
        let mut inner =
            ReleaseReceiver::new(Receiver::with_policy(medium, install, [0; 40]), policy, key);
        if let Some(proof) = published {
            inner
                .prepare(&proof.envelope()?)
                .map_err(|_| Error::Invalid)?;
        }
        let target_info = wire::encode_target_info(current.slot(), current.identity());
        Ok(Self {
            inner,
            published,
            target_info,
        })
    }

    /// Report the confirmed running image used to derive the receiver's slot and release policy.
    #[must_use]
    pub const fn target_info(&self) -> [u8; wire::TARGET_INFO_BYTES] {
        self.target_info
    }

    /// Verify the release while radio timing permits expensive computation.
    /// The write gate remains closed until an authorized connection replays it.
    ///
    /// # Errors
    /// Rejects bad signatures, stale versions, incompatible images and release changes
    /// during an owned transfer.
    pub fn prepare(&mut self, envelope: &Envelope) -> Result<(), AdmissionError> {
        if let Some(proof) = self.published
            && !proof
                .envelope()
                .is_ok_and(|stored| stored.encode() == envelope.encode())
        {
            self.inner.suspend();
            return Err(AdmissionError::TransferBound);
        }
        self.inner.prepare(envelope)
    }

    /// Open the current trusted transport connection by replaying the verified envelope.
    ///
    /// # Errors
    /// Returns a proof error on any mismatch.
    pub fn admit_prepared(&mut self, envelope: &Envelope) -> Result<(), AdmissionError> {
        self.inner.admit_prepared(envelope)
    }

    /// Close admission and suspend the current download on transport disconnect.
    pub fn suspend(&mut self) {
        self.inner.suspend();
    }

    /// Discard a verified offer or a suspended transfer on local cancellation.
    /// A published install or ambiguous media state remains protected.
    pub fn abort_suspended(&mut self) -> bool {
        self.published.is_none() && (self.inner.abort_suspended() || self.inner.abort_prepared())
    }

    /// Report pending work for the role-change and reboot barriers.
    /// A verified offer keeps maintenance open while waiting for the first BEGIN.
    #[must_use]
    pub fn status(&self) -> MaintenanceStatus {
        if self.published.is_some() {
            return MaintenanceStatus::InstallPending;
        }
        match self.inner.maintenance_status() {
            MaintenanceStatus::Idle if self.inner.has_prepared_release() => {
                MaintenanceStatus::Suspended
            }
            status => status,
        }
    }

    /// Advance one authorized short OTA write when the board admits its work budget.
    /// A pending step must be polled with the same frame or suspended on disconnect.
    pub fn poll_write(
        &mut self,
        frame: &[u8],
        permit: impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        if frame.len() > ATT_VALUE {
            return Poll::Ready(Err(Error::Invalid));
        }
        if self.published.is_some() && frame != [3] {
            return Poll::Ready(Err(Error::Pending));
        }
        self.inner.poll_receive_with_budget(frame, permit)
    }
}

struct SlotFlash<'a, M> {
    media: &'a mut M,
    area: UpdateArea,
}

impl<M: Medium> Medium for SlotFlash<'_, M> {
    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<(), Error> {
        if !self.area.permits_read(address, out.len()) {
            return Err(Error::Invalid);
        }
        self.media.read(address, out)
    }

    fn erase(&mut self, address: u32) -> Result<(), Error> {
        if !self.area.permits_erase(address) {
            return Err(Error::Invalid);
        }
        self.media.erase(address)
    }

    fn program(&mut self, address: u32, data: &[u8]) -> Result<(), Error> {
        if !self.area.permits_program(address, data.len()) {
            return Err(Error::Invalid);
        }
        self.media.program(address, data)
    }
}

struct Staging<'a, T> {
    baseline: JournalRecord,
    binding: Option<AppBinding<'a>>,
    candidate: Option<Proof>,
    started: bool,
    scan: Option<ImageScan>,
    verified: bool,
    timing: PhantomData<T>,
}

impl<M: Medium, T: Timing> Install<SlotFlash<'_, M>, PAGE> for Staging<'_, T> {
    type Geometry = T;

    fn bind_release(&mut self, release: ReleaseManifest, proof: &Envelope) {
        self.candidate = Proof::pack(&release, proof);
        self.started = false;
    }

    fn poll_begin(
        &mut self,
        flash: &mut SlotFlash<'_, M>,
        pin: &[u8; 40],
        permit: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        self.clear_scan();
        self.started = false;
        let candidate = self.candidate.ok_or(Error::Invalid)?;
        if candidate.pin() != *pin || candidate.slot() != flash.area.slot() {
            return Poll::Ready(Err(Error::Invalid));
        }
        if !permit(T::JOURNAL_READ_US) {
            return Poll::Pending;
        }
        let current = boot::load(flash.media)?;
        if current != self.baseline {
            return Poll::Ready(Err(Error::Pending));
        }
        self.started = true;
        Poll::Ready(Ok(candidate.slot().range().start))
    }

    fn first_page(&self, pin: &[u8; 40], page: &[u8; PAGE]) -> Result<(), Error> {
        let candidate = self.candidate.ok_or(Error::Invalid)?;
        if !crate::ab_layout::validate_vectors(candidate.slot(), boot::word(pin), page) {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn poll_finish(
        &mut self,
        flash: &mut SlotFlash<'_, M>,
        pin: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE])>,
        permit: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let result = self.finish(flash, pin, transfer, permit);
        if result.is_ready() {
            self.clear_scan();
            self.started = false;
        }
        result
    }

    fn cancel_verification(&mut self) {
        self.clear_scan();
    }
}

impl<T: Timing> Staging<'_, T> {
    fn clear_scan(&mut self) {
        self.scan = None;
        self.verified = false;
    }

    fn finish<M: Medium>(
        &mut self,
        flash: &mut SlotFlash<'_, M>,
        pin: &[u8; 40],
        transfer: Option<(u32, &mut [u8; PAGE])>,
        permit: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        let next = self.candidate.ok_or(Error::Invalid)?;
        if next.pin() != *pin || next.slot() != flash.area.slot() {
            return Poll::Ready(Err(Error::Invalid));
        }
        let confirmed = match self.baseline.state {
            State::Stable(confirmed) => confirmed,
            State::Pending { confirmed, trial } if transfer.is_none() && trial == next => confirmed,
            _ => return Poll::Ready(Err(Error::Invalid)),
        };
        let published = State::Pending {
            confirmed,
            trial: next,
        };
        let Some((received, page)) = transfer else {
            if self.scan.is_none() {
                if !permit(T::JOURNAL_READ_US) {
                    return Poll::Pending;
                }
                if boot::load(flash.media)?.state != published {
                    return Poll::Ready(Err(Error::Invalid));
                }
            }
            if !permit(T::SCAN_US) {
                return Poll::Pending;
            }
            let scan = self.scan.get_or_insert_with(ImageScan::new);
            return read_image_step(scan, flash, next, &mut [0; PAGE], self.binding);
        };
        if !self.started || received != next.length() {
            return Poll::Ready(Err(Error::Invalid));
        }
        if !self.verified {
            if !permit(T::SCAN_US) {
                return Poll::Pending;
            }
            let scan = self.scan.get_or_insert_with(ImageScan::new);
            ready!(read_image_step(scan, flash, next, page, self.binding))?;
            self.verified = true;
            return Poll::Pending;
        }
        if !permit(T::JOURNAL_APPEND_US) {
            return Poll::Pending;
        }
        let mut journal = journal(flash.media)?;
        Poll::Ready(journal.append(Some(self.baseline), published).map(|_| ()))
    }
}
