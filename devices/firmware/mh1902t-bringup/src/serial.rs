//! Reference-specific startup, telemetry, quiet time and one-reset policy.
//! The device runtime owns the byte queues, exclusion, IRQ servicing and NVIC.
use super::{Bus, fail, hw, optional};
use core::{
    marker::PhantomData,
    sync::atomic::{
        AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use hw::uart::Error;
use mh1902t_uart_irq::{Error as IrqError, Line, Observer, Port as Irq};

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

pub(super) trait Channel: Line {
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

pub(super) struct Monitor<P>(PhantomData<P>);
impl<P: Channel> Observer for Monitor<P> {
    fn on_enable() {
        #[cfg(feature = "sdk-replay")]
        P::on_enable();
    }
}

#[repr(C)]
pub(super) struct Port<P: Channel, const RX: usize, const TX: usize> {
    quiet_start: AtomicU32,
    pub(super) irq: Irq<P, RX, TX, Monitor<P>>,
}

impl<P: Channel, const RX: usize, const TX: usize> Port<P, RX, TX> {
    // SAFETY: one statically allocated endpoint for each bound vector.
    pub(super) const unsafe fn new() -> Self {
        Self {
            quiet_start: AtomicU32::new(0),
            // SAFETY: the firmware binds one endpoint to its matching line
            // and reserves its pins before startup in either scheduler.
            irq: unsafe { Irq::new() },
        }
    }

    // Publish before touching the hardware. Keep ownership if rollback failed,
    // including a failed NVIC readback after successful peripheral setup.
    #[inline(never)]
    pub(super) fn open(
        &self,
        start: impl FnOnce() -> Result<(), IrqError>,
    ) -> Result<(), IrqError> {
        P::OWNED.store(1, Release);
        let result = start();
        if matches!(
            result,
            Err(IrqError::Start {
                retained: false,
                ..
            })
        ) {
            P::OWNED.store(0, Release);
        }
        result
    }

    #[cfg(any(feature = "uart2", not(feature = "uart1-rx-hex")))]
    pub(super) fn start(&self, clock: hw::Clocks) {
        let tag = match self.open(|| self.irq.start(&mut Bus, clock, 115_200)) {
            Ok(()) => return,
            Err(IrqError::Nvic) => fail(P::IRQ_ERROR),
            Err(IrqError::Start { cause, .. }) => reason(cause),
            Err(_) => *b"LOCK",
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
        match self.irq.on_interrupt(&mut Bus) {
            Ok(()) => {}
            Err(IrqError::Driver(error)) => self.note(error),
            Err(_) => fail(P::IRQ_ERROR),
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
        match self.irq.read(bytes) {
            Ok(n) => {
                P::RX_BYTES.fetch_add(n as u32, Relaxed);
                #[cfg(feature = "sdk-replay")]
                P::observe(&bytes[..n]);
                Ok(Some(n))
            }
            Err(IrqError::Driver(Error::RecoveryRequired)) if P::RECOVERIES.load(Relaxed) == 0 => {
                // One reset per boot. Require at least one full 1 ms tick
                // without a byte, error or active receiver before rearming.
                // The 100 tick heartbeat deadline and timer guard stay active.
                let Ok(settling) = self.irq.settling() else {
                    fail(P::RECOVERY_ERROR)
                };
                if !settling {
                    if self.irq.begin_recovery(&mut Bus).is_err() {
                        return Err(P::RECOVERY_ERROR);
                    }
                    self.quiet_start.store(super::ticks(), Relaxed);
                    return Ok(None);
                } else if super::ticks().wrapping_sub(self.quiet_start.load(Relaxed)) >= 2 {
                    let armed = match self.irq.finish_recovery(&mut Bus) {
                        Ok(()) => true,
                        Err(IrqError::Nvic) => false,
                        Err(_) => return Err(P::RECOVERY_ERROR),
                    };
                    P::RECOVERIES.store(1, Relaxed);
                    if !armed {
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
            Err(IrqError::Driver(_)) => Err(P::REPEATED),
            Err(_) => fail(P::IRQ_ERROR),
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
        // No sideband handshake in the generic reference. Even an idle UART
        // cannot prove the peer will remain quiet. Keep its route until reset.
        if self.irq.isolate(&mut Bus).is_ok() {
            optional::CLEANUP.fetch_or(P::RETAINED, Relaxed);
        } else {
            self.interrupted();
        }
    }
}
