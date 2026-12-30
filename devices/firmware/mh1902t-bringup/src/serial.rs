//! One statically owned driver per NVIC line. Both schedulers use the same
//! critical section, shutdown sequence and foreground recovery policy.
use super::{Bus, fail, hw, optional};
use core::{
    arch::asm,
    cell::UnsafeCell,
    sync::atomic::{
        AtomicBool, AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use hw::uart::{Error, Instance, Uart};

pub(super) const HEX: &[u8; 16] = b"0123456789ABCDEF";

// Keep the existing UART1 passive monitor tags. Full duplex uses both pads.
#[cfg(any(
    feature = "uart2",
    not(feature = "uart1-rx-hex"),
    feature = "uart1-rx-diag"
))]
pub(super) fn reason(error: hw::uart::StartError) -> [u8; 4] {
    use hw::uart::StartError as E;
    match error {
        E::Running => *b"OPEN",
        E::RecoveryRequired => *b"ISOL",
        E::Capacity => *b"SIZE",
        E::Baud => *b"BAUD",
        E::ClockInUse => *b"BUSY",
        E::TxPad => *b"PAD5",
        E::Gate => *b"GATE",
        E::Mux if cfg!(feature = "uart1-rx-diag") => *b"MUX4",
        E::Mux => *b"PMUX",
        E::NotReady => *b"RDY1",
        E::Dlab => *b"DLAB",
        E::Divisor => *b"DIVR",
        E::Bank => *b"BANK",
        E::Format => *b"LCR3",
        E::Mask => *b"MASK",
        E::Fifo => *b"FIFO",
        E::Line(bits) => [
            b'L',
            b'S',
            HEX[usize::from(bits >> 4)],
            HEX[usize::from(bits & 15)],
        ],
        E::NotIdle => *b"TEMT",
        E::Arm => *b"ARM1",
    }
}

pub(super) trait Channel: Instance {
    const OWNED: &'static AtomicU32;
    const RX_BYTES: &'static AtomicU32;
    const FIRST: &'static AtomicU32;
    const RECOVERIES: &'static AtomicU32;
    const INCOMPLETE: u32;
    const RETAINED: u32 = Self::INCOMPLETE << 8;
    // Four consecutive diagnostics per port: setup, NVIC, recovery, repeated fault.
    const START: u32;
    const IRQ_ERROR: u32 = Self::START + 1;
    const RECOVERY_ERROR: u32 = Self::START + 2;
    const REPEATED: u32 = Self::START + 3;

    #[cfg(feature = "sdk-replay")]
    fn on_enable();
    #[cfg(feature = "sdk-replay")]
    fn observe(bytes: &[u8]);
}

// Keep the claim flag and tick beside the base address for short Thumb
// accesses, regardless of the queue capacities. No external ABI is exposed.
#[repr(C)]
pub(super) struct Port<P: Channel, const RX: usize, const TX: usize> {
    claimed: AtomicBool,
    quiet_start: AtomicU32,
    driver: UnsafeCell<Uart<P, RX, TX>>,
}

// SAFETY: only with_port accesses the driver. It masks interrupts on this
// single core and uses an atomic claim against terminal exception preemption.
// No reference escapes. Channel is restricted to stateless chip mappings.
unsafe impl<P: Channel, const RX: usize, const TX: usize> Sync for Port<P, RX, TX> {}

fn critical<T>(operation: impl FnOnce() -> T) -> T {
    let saved: u32;
    // SAFETY: privileged task, foreground or ISR. Preserve PRIMASK and
    // leave FreeRTOS BASEPRI unchanged. No sleeping or kernel calls inside.
    unsafe {
        asm!("mrs {}, PRIMASK","cpsid i",out(reg)saved,options(nostack));
    }
    let result = operation();
    // SAFETY: same execution context as the matching cpsid above.
    unsafe {
        asm!("msr PRIMASK, {}", "isb", in(reg)saved,options(nostack));
    }
    result
}

impl<P: Channel, const RX: usize, const TX: usize> Port<P, RX, TX> {
    const BIT: u32 = 1 << P::IRQ;

    pub(super) const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            quiet_start: AtomicU32::new(0),
            driver: UnsafeCell::new(Uart::new()),
        }
    }

    pub(super) fn with_port<T>(
        &self,
        operation: impl FnOnce(&mut Uart<P, RX, TX>) -> T,
    ) -> Option<T> {
        critical(|| {
            if self.claimed.swap(true, Acquire) {
                return None;
            }
            // SAFETY: unique claim, including terminal preemption. Both profiles
            // abort on panic and no error path resumes an interrupted owner.
            let value = operation(unsafe { &mut *self.driver.get() });
            self.claimed.store(false, Release);
            Some(value)
        })
    }

    // Share this barrier sequence across setup, ISR, recovery and shutdown.
    // Inlining each copy pushes the size-optimized diagnostic past two sectors.
    #[inline(never)]
    pub(super) fn disable(&self) {
        // SAFETY: NVIC write-one-to-disable, this IRQ only. Do not disturb TIMM0.
        unsafe {
            (0xe000_e180 as *mut u32).write_volatile(Self::BIT);
            asm!("dsb", "isb", options(nostack));
        }
    }

    pub(super) fn try_enable(&self) -> bool {
        // An immediately pending line error may disable this IRQ in the ISR.
        // Finish readback before restoring PRIMASK to distinguish that from
        // an actual NVIC failure.
        critical(|| {
            // SAFETY: the port is initialized, its owner has released the borrow
            // and this IRQ is still disabled. Priority 12, no kernel API from the ISR.
            unsafe {
                let priority = (0xe000_e400 + P::IRQ) as *mut u8;
                priority.write_volatile(0xc0);
                (0xe000_e280 as *mut u32).write_volatile(Self::BIT);
                (0xe000_e100 as *mut u32).write_volatile(Self::BIT);
                asm!("dsb", "isb", options(nostack));
                #[cfg(feature = "sdk-replay")]
                P::on_enable();
                let enabled = priority.read_volatile() == 0xc0
                    && (0xe000_e100 as *const u32).read_volatile() & Self::BIT != 0;
                if !enabled {
                    self.disable();
                }
                enabled
            }
        })
    }

    // Publish ownership before touching the hardware. A failed rollback must
    // leave the route retained even if the port never became usable.
    #[inline(never)]
    pub(super) fn open<E>(
        &self,
        start: impl FnOnce(&mut Uart<P, RX, TX>) -> Result<(), E>,
    ) -> Option<Result<(), E>> {
        P::OWNED.store(1, Release);
        self.with_port(|port| {
            let result = start(port);
            if result.is_err() && !port.isolated() {
                P::OWNED.store(0, Release);
            }
            result
        })
    }

    #[cfg(any(feature = "uart2", not(feature = "uart1-rx-hex")))]
    pub(super) fn start(&self, clock: hw::Clocks) {
        self.disable();
        let tag = match self.open(|p| p.start_detailed(&mut Bus, clock, 115_200)) {
            Some(Ok(())) => {
                if !self.try_enable() {
                    fail(P::IRQ_ERROR)
                }
                return;
            }
            Some(Err(error)) => reason(error),
            None => *b"LOCK",
        };
        P::FIRST.store(u32::from_le_bytes(tag), Relaxed);
        fail(P::START)
    }

    pub(super) fn note(&self, error: Error) {
        let code = match error {
            Error::Line(bits) => 0x100 | u32::from(bits),
            Error::Overflow => 0x200,
            Error::Interrupt(id) => 0x300 | u32::from(id),
            Error::TxTimeout => 0x400,
            _ => 0x500,
        };
        let _ = P::FIRST.compare_exchange(0, code, Relaxed, Relaxed);
    }

    pub(super) fn interrupt(&self) {
        match self.with_port(|port| port.on_interrupt(&mut Bus)) {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                self.disable();
                self.note(error);
            }
            None => fail(P::IRQ_ERROR),
        }
    }

    #[cfg(any(feature = "uart2", not(feature = "uart1-rx-hex")))]
    pub(super) fn service(&self) {
        if let Err(code) = self.drain(&mut [0; 64]) {
            fail(code)
        }
    }

    // None indicates a new gap. Never join the two sides of a failed stream.
    // Keep recovery out of the full-duplex polling loop. The passive monitor
    // benefits from inlining its two-byte reads in the compact image.
    #[cfg_attr(not(feature = "uart1-rx-hex"), inline(never))]
    pub(super) fn drain(&self, bytes: &mut [u8]) -> Result<Option<usize>, u32> {
        match self.with_port(|p| p.read(bytes)) {
            Some(Ok(n)) => {
                P::RX_BYTES.fetch_add(n as u32, Relaxed);
                #[cfg(feature = "sdk-replay")]
                P::observe(&bytes[..n]);
                Ok(Some(n))
            }
            Some(Err(Error::RecoveryRequired)) if P::RECOVERIES.load(Relaxed) == 0 => {
                // One reset per boot. Require at least one full 1 ms tick
                // without a byte, error or active receiver before rearming.
                // The 100 tick heartbeat deadline and timer guard stay active.
                self.disable();
                let Some(settling) = self.with_port(|p| p.settling()) else {
                    fail(P::RECOVERY_ERROR)
                };
                if !settling {
                    if self.with_port(|p| p.begin_recovery(&mut Bus)) != Some(Ok(())) {
                        return Err(P::RECOVERY_ERROR);
                    }
                    self.quiet_start.store(super::ticks(), Relaxed);
                    return Ok(None);
                } else if super::ticks().wrapping_sub(self.quiet_start.load(Relaxed)) >= 2 {
                    if self.with_port(|p| p.finish_recovery(&mut Bus)) != Some(Ok(())) {
                        return Err(P::RECOVERY_ERROR);
                    }
                    P::RECOVERIES.store(1, Relaxed);
                    if !self.try_enable() {
                        #[cfg(feature = "uart1-rx-diag")]
                        {
                            self.shutdown();
                            return Err(P::IRQ_ERROR);
                        }
                        #[cfg(not(feature = "uart1-rx-diag"))]
                        fail(P::IRQ_ERROR)
                    }
                }
                Ok(Some(0))
            }
            Some(Err(_)) => Err(P::REPEATED),
            None => fail(P::IRQ_ERROR),
        }
    }

    pub(super) fn interrupted(&self) {
        if P::OWNED.load(Acquire) != 0 {
            optional::CLEANUP.fetch_or(P::RETAINED | P::INCOMPLETE, Relaxed);
        }
    }

    pub(super) fn shutdown(&self) {
        if P::OWNED.load(Acquire) == 0 {
            return;
        }
        #[cfg(all(feature = "sdk-replay", feature = "uart2"))]
        super::replay::port_shutdown(P::IRQ);
        self.disable();
        // No sideband handshake in the generic reference. Even an idle UART
        // cannot prove the peer will remain quiet. Keep its route until reset.
        if self.with_port(|p| p.isolate(&mut Bus)) == Some(Ok(())) {
            optional::CLEANUP.fetch_or(P::RETAINED, Relaxed);
        } else {
            self.interrupted();
        }
    }
}
