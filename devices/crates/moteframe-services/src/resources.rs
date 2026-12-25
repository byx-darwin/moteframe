//! One bit per board-defined resource, including routes, pads and shared controllers.
//! Every client must use the same map. Claims never touch hardware.
use core::sync::atomic::{AtomicU32, Ordering};

/// Claim rejection. No partial claim survives an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Empty request or a bit requested in both modes.
    Invalid,
    /// Not present, or a write to an observation-only resource.
    Denied,
    /// Already held by a consumer, including a quarantined transfer.
    Busy,
}

/// Evidence from the hardware adapter at the end of a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// Transfer and callbacks have stopped and hardware has been restored.
    Idle,
    /// Timeout, unclear completion, or incomplete cleanup.
    Uncertain,
}

/// Exclusive arbitration domain. A read also excludes concurrent reconfiguration.
pub struct Map {
    read_only: u32,
    control: u32,
    held: AtomicU32,
}

impl Map {
    /// Unlisted bits are denied. Read-only wins for overlapping permissions.
    #[must_use]
    pub const fn new(read_only: u32, control: u32) -> Self {
        Self {
            read_only,
            control: control & !read_only,
            held: AtomicU32::new(0),
        }
    }

    /// Atomic occupancy snapshot, never authorization for a subsequent write.
    #[must_use]
    pub fn held(&self) -> u32 {
        self.held.load(Ordering::Acquire)
    }

    /// Claim the complete route before any mux, bus or clock mutation.
    ///
    /// # Errors
    /// Returns the validation or ownership error without reserving a subset.
    pub fn claim(&self, observe: u32, drive: u32) -> Result<Lease<'_>, Error> {
        let bits = observe | drive;
        if bits == 0 || observe & drive != 0 {
            return Err(Error::Invalid);
        }
        if observe & !(self.read_only | self.control) != 0 || drive & !self.control != 0 {
            return Err(Error::Denied);
        }
        self.held
            .try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                (held & bits == 0).then_some(held | bits)
            })
            .map_err(|_| Error::Busy)?;
        Ok(Lease {
            map: self,
            bits,
            drive,
            quarantined: false,
        })
    }
}

/// Dropping this token leaves the claim held until reset. Never auto-release
/// on error: the peripheral may still be driving a pad or accessing memory.
#[must_use]
pub struct Lease<'a> {
    map: &'a Map,
    bits: u32,
    drive: u32,
    quarantined: bool,
}

impl Lease<'_> {
    /// All selected resources may be observed without changing their configuration.
    #[must_use]
    pub const fn readable(&self, bits: u32) -> bool {
        !self.quarantined && bits != 0 && bits & !self.bits == 0
    }

    /// All selected resources may be configured or driven.
    #[must_use]
    pub const fn writable(&self, bits: u32) -> bool {
        !self.quarantined && bits != 0 && bits & !self.drive == 0
    }

    /// Return the route to the board after verified shutdown.
    ///
    /// # Errors
    /// Returns an inert lease on uncertainty. After explicit recovery the
    /// owner may submit that lease again with confirmed idle evidence.
    pub fn release(mut self, completion: Completion) -> Result<(), Self> {
        if completion == Completion::Uncertain {
            self.quarantined = true;
            return Err(self);
        }
        self.map.held.fetch_and(!self.bits, Ordering::Release);
        Ok(())
    }
}

impl core::fmt::Debug for Map {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Map")
            .field("used", &self.held().count_ones())
            .finish_non_exhaustive()
    }
}
impl core::fmt::Debug for Lease<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Lease")
            .field("quarantined", &self.quarantined)
            .finish_non_exhaustive()
    }
}
