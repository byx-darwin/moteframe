//! One static UART owner per enabled MH1902T external interrupt.
//!
//! The firmware binds the vectors and provides the register backend, pin plan,
//! stable clocks and foreground policy. There is no kernel or board dependency.
//! The actual interrupt controller is available only on bare-metal ARM.
#![no_std]
#![cfg(any(feature = "uart1", feature = "uart2"))]
#![deny(unsafe_op_in_unsafe_fn)]

use mh1902t_chip::peripherals::{
    self as hw,
    uart::{Error as Driver, Instance, StartError},
};

/// An enabled, sealed mapping. Chip feature unification cannot enable a second IRQ here.
pub trait Line: Instance {}
#[cfg(feature = "uart1")]
impl Line for hw::uart1::Channel {}
#[cfg(feature = "uart2")]
impl Line for hw::uart2::Channel {}

/// Optional enable/readback interposition for a simulated controller.
/// Runs with interrupts masked. Do not block, borrow the driver or call the kernel.
pub trait Observer {
    /// Called after the enable barrier, before reading priority and enable state.
    fn on_enable();
}
impl Observer for () {
    fn on_enable() {}
}

/// Startup, ownership or stream failure. No rejected writes are retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Re-entry while a call holds the driver. Only terminal isolation can still mask the IRQ.
    Busy,
    /// First setup error. Keep the pins reserved if rollback failed.
    Start {
        /// Detailed chip setup failure.
        cause: StartError,
        /// The failed transaction still owns the route.
        retained: bool,
    },
    /// The NVIC did not confirm the priority and enable bit. Isolate and reset.
    Nvic,
    /// Driver error, including a stream gap or full transmit queue.
    Driver(Driver),
}

/// Cumulative queue events for one port, not payload byte counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// TX requests rejected for lack of queue space.
    pub rejected: u32,
    /// Software RX queue overflows, independent of hardware line errors.
    pub overflows: u32,
}

#[cfg(any(test, all(target_arch = "arm", target_os = "none")))]
pub use device::Port;

#[cfg(any(test, all(target_arch = "arm", target_os = "none")))]
mod device {
    use super::{Driver, Error, Line, Observer, StartError, hw};
    use core::{
        cell::{Cell, UnsafeCell},
        fmt,
        marker::PhantomData,
        sync::atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    };
    use hw::{
        Clocks, Registers,
        uart::{Fault, Uart},
    };
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Route {
        Closed,
        Owned,
        Unarmed,
        Terminal,
    }

    /// Common interrupt/task endpoint with byte capacities RX and TX.
    /// A zero TX capacity selects the passive receiver. No borrow escapes a call.
    #[repr(C)]
    pub struct Port<P: Line, const RX: usize, const TX: usize, H: Observer = ()> {
        claimed: AtomicBool,
        route: Cell<Route>,
        driver: UnsafeCell<Uart<P, RX, TX>>,
        hook: PhantomData<fn() -> H>,
    }

    // SAFETY: with_port is the sole accessor to route and driver, with an atomic
    // claim even against unmaskable preemption. P is a sealed stateless mapping,
    // H supplies a static callback only. Never hand out references to the queues.
    unsafe impl<P: Line, const RX: usize, const TX: usize, H: Observer> Sync for Port<P, RX, TX, H> {}

    impl<P: Line, const RX: usize, const TX: usize, H: Observer> fmt::Debug for Port<P, RX, TX, H> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Port").finish_non_exhaustive()
        }
    }

    mod nvic {
        #[cfg(not(test))]
        use core::arch::asm;

        pub(super) const fn mask(irq: u32) -> u32 {
            1 << irq
        }

        #[cfg(not(test))]
        pub(super) fn critical<T>(operation: impl FnOnce() -> T) -> T {
            let saved: u32;
            // SAFETY: the port contract requires privileged single-core execution
            // and abort on panic. Save PRIMASK without touching BASEPRI.
            unsafe {
                asm!("mrs {}, PRIMASK", "cpsid i", out(reg) saved, options(nostack));
            }
            let result = operation();
            // SAFETY: same privilege and context. The claim is released before
            // pending interrupts can execute.
            unsafe {
                asm!("msr PRIMASK, {}", "isb", in(reg) saved, options(nostack));
            }
            result
        }

        #[cfg(not(test))]
        #[inline(never)]
        pub(super) fn disable(irq: u32) {
            // SAFETY: sealed IRQ6 or IRQ29, write-one-to-disable only our line.
            unsafe {
                (0xe000_e180 as *mut u32).write_volatile(mask(irq));
                asm!("dsb", "isb", options(nostack));
            }
        }

        #[cfg(not(test))]
        pub(super) fn arm<H: super::Observer>(irq: u32) -> bool {
            let priority = (0xe000_e400 + irq) as *mut u8;
            let bit = mask(irq);
            // SAFETY: the port owns this line. PRIMASK stays set through readback
            // so a pending line error cannot race confirmation of the enable bit.
            unsafe {
                priority.write_volatile(0xc0);
                (0xe000_e280 as *mut u32).write_volatile(bit);
                (0xe000_e100 as *mut u32).write_volatile(bit);
                asm!("dsb", "isb", options(nostack));
                H::on_enable();
                priority.read_volatile() == 0xc0
                    && (0xe000_e100 as *const u32).read_volatile() & bit != 0
            }
        }

        // Host tests check claims and lifecycle only. QEMU exercises the real NVIC.
        #[cfg(test)]
        pub(super) fn critical<T>(operation: impl FnOnce() -> T) -> T {
            operation()
        }
        #[cfg(test)]
        pub(super) fn disable(irq: u32) {
            let _ = mask(irq);
        }
        #[cfg(test)]
        pub(super) fn arm<H: super::Observer>(_: u32) -> bool {
            H::on_enable();
            true
        }
    }

    impl<P: Line, const RX: usize, const TX: usize, H: Observer> Port<P, RX, TX, H> {
        /// Create one owner without accessing any hardware.
        ///
        /// # Safety
        /// Reserve this mapping, IRQ and pins exclusively for this static object.
        /// Use privileged, single-core MH1902T execution, abort on panic and one
        /// foreground owner. Bind only the matching vector. Keep register backends
        /// bounded, consistent and nonblocking. Terminal exceptions must not resume
        /// or take over an interrupted operation. The owner remains until reset.
        #[must_use]
        pub const unsafe fn new() -> Self {
            Self {
                claimed: AtomicBool::new(false),
                route: Cell::new(Route::Closed),
                driver: UnsafeCell::new(Uart::new()),
                hook: PhantomData,
            }
        }

        fn with_port<T>(
            &self,
            operation: impl FnOnce(&mut Uart<P, RX, TX>) -> Result<T, Error>,
        ) -> Result<T, Error> {
            nvic::critical(|| {
                if self.claimed.swap(true, Acquire) {
                    return Err(Error::Busy);
                }
                // SAFETY: exclusive claim until release. No returned T borrows
                // the driver. A terminal preemption cannot steal this claim.
                let result = operation(unsafe { &mut *self.driver.get() });
                self.claimed.store(false, Release);
                result
            })
        }

        /// Mask this IRQ only. Intended for terminal shutdown or pre-start parking.
        /// This does not release the route or clear an outstanding fault.
        pub fn disable(&self) {
            nvic::disable(P::IRQ);
        }

        fn arm(&self) -> Result<(), Error> {
            if !nvic::arm::<H>(P::IRQ) {
                self.disable();
                self.route.set(Route::Unarmed);
                return Err(Error::Nvic);
            }
            Ok(())
        }

        fn open(
            &self,
            start: impl FnOnce(&mut Uart<P, RX, TX>) -> Result<(), StartError>,
        ) -> Result<(), Error> {
            self.with_port(|p| {
                if self.route.get() != Route::Closed {
                    return Err(Error::Start {
                        // An empty read checks chip state without consuming bytes
                        // or touching registers. A recovered stream may still
                        // retain a historical fault, so fault() is insufficient.
                        cause: if self.route.get() == Route::Owned && p.read(&mut []).is_ok() {
                            StartError::Running
                        } else {
                            StartError::RecoveryRequired
                        },
                        retained: true,
                    });
                }
                self.disable();
                if let Err(cause) = start(p) {
                    let retained = p.isolated();
                    if retained {
                        self.route.set(Route::Terminal);
                    }
                    return Err(Error::Start { cause, retained });
                }
                self.route.set(Route::Owned);
                self.arm()
            })
        }

        /// Start full duplex at the requested baud rate and enable IRQ priority 0xc0.
        /// # Errors
        /// Reports setup and rollback separately. A duplicate start preserves the live port.
        pub fn start(
            &self,
            io: &mut impl Registers,
            clock: Clocks,
            baud: u32,
        ) -> Result<(), Error> {
            self.open(|p| p.start_detailed(io, clock, baud))
        }

        fn active<T>(
            &self,
            f: impl FnOnce(&mut Uart<P, RX, TX>) -> Result<T, Driver>,
        ) -> Result<T, Error> {
            self.with_port(|p| {
                match self.route.get() {
                    Route::Unarmed => return Err(Error::Nvic),
                    Route::Terminal => return Err(Error::Driver(Driver::RecoveryRequired)),
                    Route::Closed | Route::Owned => {}
                }
                match f(p) {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        if !matches!(e, Driver::Full | Driver::Busy) {
                            self.disable();
                        }
                        Err(Error::Driver(e))
                    }
                }
            })
        }

        /// Service a single interrupt cause and at most one FIFO. No RTOS calls.
        /// # Errors
        /// A driver fault masks this line before returning to the caller.
        pub fn on_interrupt(&self, io: &mut impl Registers) -> Result<(), Error> {
            self.active(|p| p.on_interrupt(io))
        }

        /// Copy up to `dst.len()` bytes from the current stream.
        /// # Errors
        /// Inactive or interrupted streams deliver no bytes.
        pub fn read(&self, dst: &mut [u8]) -> Result<usize, Error> {
            self.active(|p| p.read(dst))
        }

        /// Queue the entire request. This is not a wire-completion indication.
        /// # Errors
        /// A full queue rejects without masking the line. Do not replay uncertain writes.
        pub fn enqueue(&self, io: &mut impl Registers, bytes: &[u8]) -> Result<(), Error> {
            self.active(|p| p.enqueue(io, bytes))
        }

        /// Check both the software queue and the shift register.
        /// # Errors
        /// Propagates read-to-clear line faults as well as unavailable ownership.
        pub fn tx_idle(&self, io: &mut impl Registers) -> Result<bool, Error> {
            self.active(|p| p.tx_idle(io))
        }

        /// Expire a pending TX at the foreground owner's deadline. Physical completion wins.
        /// # Errors
        /// A timeout masks the IRQ and records any uncertain or unsent data.
        pub fn expire_tx(&self, io: &mut impl Registers) -> Result<(), Error> {
            self.active(|p| p.expire_tx(io))
        }

        /// Snapshot the two saturating counts under the same claim.
        /// # Errors
        /// Returns Busy on re-entry.
        pub fn counters(&self) -> Result<super::Counters, Error> {
            self.with_port(|p| {
                Ok(super::Counters {
                    rejected: p.rejected(),
                    overflows: p.overflows(),
                })
            })
        }

        /// Snapshot the last fault, including rollback and TX uncertainty.
        /// # Errors
        /// Returns Busy if interrupted during another access.
        pub fn fault(&self) -> Result<Option<Fault>, Error> {
            self.with_port(|p| Ok(p.fault()))
        }

        /// Query whether a reset is waiting for a quiet receive interval.
        /// # Errors
        /// Returns Busy on re-entry.
        pub fn settling(&self) -> Result<bool, Error> {
            self.with_port(|p| Ok(p.settling()))
        }

        /// Reset a faulted stream. Discard partial frames and keep the line masked.
        /// # Errors
        /// Only a faulted, still owned stream can enter recovery.
        pub fn begin_recovery(&self, io: &mut impl Registers) -> Result<(), Error> {
            self.active(|p| p.begin_recovery(io))
        }

        /// After the caller's quiet interval, verify local idleness and rearm.
        /// # Errors
        /// Activity or failed readback leaves the line masked. No bytes are replayed.
        pub fn finish_recovery(&self, io: &mut impl Registers) -> Result<(), Error> {
            self.with_port(|p| {
                if self.route.get() != Route::Owned || !p.settling() {
                    return Err(Error::Driver(Driver::RecoveryRequired));
                }
                p.finish_recovery(io).map_err(Error::Driver)?;
                self.arm()
            })
        }

        /// Terminal shutdown with no peer handshake. Retain the pins until reset.
        /// # Errors
        /// A terminal exception can interrupt an owner. In that case this
        /// still masks the NVIC line and returns Busy without touching the UART.
        /// Record incomplete cleanup and never resume the interrupted code.
        pub fn isolate(&self, io: &mut impl Registers) -> Result<(), Error> {
            self.disable();
            self.with_port(|p| {
                self.route.set(Route::Terminal);
                p.isolate(io).map_err(Error::Driver)
            })
        }
    }

    impl<P: Line, const RX: usize, H: Observer> Port<P, RX, 0, H> {
        /// Start a passive receiver. The application must park TX as a GPIO input first.
        /// # Errors
        /// As for full duplex, including a rejected TX pad configuration.
        pub fn start_rx_only(
            &self,
            io: &mut impl Registers,
            clock: Clocks,
            baud: u32,
        ) -> Result<(), Error> {
            self.open(|p| p.start_rx_only_detailed(io, clock, baud))
        }
    }

    #[cfg(test)]
    mod tests {
        extern crate std;
        use super::*;
        use hw::Register;

        struct Unused;
        impl Registers for Unused {
            fn read(&mut self, _: Register) -> u32 {
                panic!("unexpected register read")
            }
            fn write(&mut self, _: Register, _: u32) {
                panic!("unexpected register write")
            }
        }

        fn exercise<P: Line>() {
            // SAFETY: no physical registers in this test. One private port per line.
            let port = unsafe { Port::<P, 4, 4>::new() };
            let mut bytes = [0x55; 4];
            assert_eq!(
                port.read(&mut bytes),
                Err(Error::Driver(Driver::NotRunning))
            );
            assert_eq!(bytes, [0x55; 4]);
            assert_eq!(port.with_port(|_| Ok(port.fault())), Ok(Err(Error::Busy)));
            assert_eq!(port.fault(), Ok(None));
            assert_eq!(port.counters(), Ok(super::super::Counters::default()));
            assert_eq!(
                port.on_interrupt(&mut Unused),
                Err(Error::Driver(Driver::NotRunning))
            );
            assert_eq!(
                port.isolate(&mut Unused),
                Err(Error::Driver(Driver::NotRunning))
            );
            assert_eq!(std::format!("{port:?}"), "Port { .. }");
        }

        #[cfg(feature = "uart1")]
        #[test]
        fn uart1_excludes_reentry() {
            exercise::<hw::uart1::Channel>();
        }

        #[cfg(feature = "uart2")]
        #[test]
        fn uart2_excludes_reentry() {
            exercise::<hw::uart2::Channel>();
        }

        #[cfg(all(feature = "uart1", feature = "uart2"))]
        #[test]
        fn distinct_claims_and_masks() {
            // SAFETY: both ports have disjoint simulated lines and no live hardware.
            let (a, b) = unsafe {
                (
                    Port::<hw::uart1::Channel, 8, 8>::new(),
                    Port::<hw::uart2::Channel, 8, 0>::new(),
                )
            };
            assert_eq!(a.with_port(|_| Ok(b.fault())), Ok(Ok(None)));
            assert_eq!(nvic::mask(6), 1 << 6);
            assert_eq!(nvic::mask(29), 1 << 29);
        }
    }
}
