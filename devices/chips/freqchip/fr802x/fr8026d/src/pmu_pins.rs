//! FR8026D QFN32 PMU pads. SDK v0.3.6 driver_pmu_gpio.c uses XOR level monitors.
//! The shared vector is IRQ 5. Only the board-wide dispatcher may own that vector.
use core::fmt;

const OUTPUT_ENABLE: u8 = 0x30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    Pp3,
    Pp4,
    Pp5,
}
impl Pin {
    pub const fn mask(self) -> u8 {
        1 << self.number()
    }
    const fn number(self) -> u8 {
        match self {
            Self::Pp3 => 3,
            Self::Pp4 => 4,
            Self::Pp5 => 5,
        }
    }
}
/// A write timeout may occur after the PMU accepted a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Alias(Pin),
    Unowned(Pin),
    /// The pad's PMU output driver is disabled.
    NotOutput(Pin),
    UnknownLatch,
    Read(u8),
    Write(u8),
    Readback(u8),
}
/// Shared foreground record of the last whole GPIO_DATA output command. The SDK's
/// GPIO_DATA read samples the pad, which cannot reconstruct the output latch.
/// All DATA writers must use this single owner. A possibly completed write poisons
/// the shadow until controlled reinitialization provides verified state again.
pub struct DataLatch(core::cell::Cell<Option<u8>>);
impl fmt::Debug for DataLatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataLatch").finish_non_exhaustive()
    }
}
impl DataLatch {
    pub const fn new(known: Option<u8>) -> Self {
        Self(core::cell::Cell::new(known))
    }
}
/// Exclusive foreground access to the selected pads and configuration bits.
pub trait Access {
    fn latch(&self) -> &DataLatch;
    fn read(&mut self, reg: u8) -> Option<u8>;
    fn write(&mut self, reg: u8, value: u8) -> bool;
    /// Release the normal GPIO driver, digital input and pulls before routing the PMU alias.
    fn float_alias(&mut self, pin: Pin) -> bool;
}
/// Each method has a fixed number of serial transactions. Retain ownership and recover
/// explicitly after an error. No method retries a write.
pub struct Pins<B> {
    bus: B,
    owned: u8,
}
impl<B> fmt::Debug for Pins<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pins").finish_non_exhaustive()
    }
}
impl<B: Access> Access for &mut B {
    fn latch(&self) -> &DataLatch {
        (**self).latch()
    }
    fn read(&mut self, address: u8) -> Option<u8> {
        (**self).read(address)
    }
    fn write(&mut self, address: u8, value: u8) -> bool {
        (**self).write(address, value)
    }
    fn float_alias(&mut self, pin: Pin) -> bool {
        (**self).float_alias(pin)
    }
}
impl<'a, B: Access> Pins<&'a mut B> {
    /// Release the caller's borrowed register adapter.
    pub fn into_inner(self) -> &'a mut B {
        self.bus
    }
}
impl<B: Access> Pins<B> {
    /// Bind the available pads on an injected adapter. Hardware claim restricts its own mask.
    pub const fn new(bus: B) -> Self {
        Self { bus, owned: 0x38 }
    }
    fn check(&self, pin: Pin) -> Result<(), Error> {
        if self.owned & pin.mask() != 0 {
            Ok(())
        } else {
            Err(Error::Unowned(pin))
        }
    }
    fn read(&mut self, r: u8) -> Result<u8, Error> {
        self.bus.read(r).ok_or(Error::Read(r))
    }
    fn write(&mut self, r: u8, v: u8) -> Result<(), Error> {
        if self.bus.write(r, v) {
            Ok(())
        } else {
            Err(Error::Write(r))
        }
    }
    fn verify(&mut self, r: u8, m: u8, v: u8) -> Result<(), Error> {
        if self.read(r)? & m == v & m {
            Ok(())
        } else {
            Err(Error::Readback(r))
        }
    }
    fn update(&mut self, r: u8, m: u8, v: u8) -> Result<(), Error> {
        let next = (self.read(r)? & !m) | (v & m);
        self.write(r, next)?;
        self.verify(r, m, v)
    }
    fn passive(&mut self, pin: Pin) -> Result<(), Error> {
        self.check(pin)?;
        if pin != Pin::Pp3 && !self.bus.float_alias(pin) {
            return Err(Error::Alias(pin));
        }
        let bit = pin.mask();
        // OUTPUT_EN is active low. Release before selecting function zero (PMU_IO).
        self.update(OUTPUT_ENABLE, bit, bit)?;
        self.update(0x2c, bit, 0)?;
        let n = pin.number();
        self.update(0x32 + n / 4, 3 << ((n % 4) * 2), 0)?;
        self.update(0x2e, bit, bit)
    }
    /// Enable an externally biased input. A level differing from reference can set status;
    /// multiple changes can coalesce. Leave already-latched reasons for the foreground.
    pub fn monitor(&mut self, pin: Pin, reference_high: bool) -> Result<(), Error> {
        self.passive(pin)?;
        self.update(0x38 + pin.number(), 0x7f, 0)?;
        let bit = pin.mask();
        self.update(0x35, bit, if reference_high { bit } else { 0 })?;
        self.update(0x34, bit, bit)?;
        // Only enable PMU_IRQ_PMU_GPIO (bit 13); no shared NVIC or sleep policy changes.
        self.update(0x49, 0x20, 0x20)
    }
    /// Preload low while released, then enable the output and verify the sampled low.
    pub fn output_low(&mut self, pin: Pin) -> Result<(), Error> {
        self.passive(pin)?;
        let bit = pin.mask();
        self.update(0x34, bit, 0)?;
        self.set_data(bit, false)?;
        self.update(OUTPUT_ENABLE, bit, 0)?;
        self.verify_data(bit, 0)
    }
    fn verify_data(&mut self, bit: u8, expected: u8) -> Result<(), Error> {
        self.verify(0x31, bit, expected)
            .inspect_err(|_| self.bus.latch().0.set(None))
    }
    fn set_data(&mut self, bit: u8, high: bool) -> Result<(), Error> {
        let prior = self.bus.latch().0.take().ok_or(Error::UnknownLatch)?;
        let next = if high { prior | bit } else { prior & !bit };
        self.write(0x31, next)?;
        self.bus.latch().0.set(Some(next));
        Ok(())
    }
    /// Drive and verify one previously configured PMU output.
    /// # Errors
    /// Rejects unowned or released pads before writing the latch. Reports a failed
    /// transaction or pin-level readback without retrying the write.
    pub fn drive(&mut self, pin: Pin, high: bool) -> Result<(), Error> {
        self.check(pin)?;
        let bit = pin.mask();
        if self.read(OUTPUT_ENABLE)? & bit != 0 {
            return Err(Error::NotOutput(pin));
        }
        self.set_data(bit, high)?;
        self.verify_data(bit, if high { bit } else { 0 })
    }
    /// Sample current levels to catch an already asserted pin when enabling monitoring.
    pub fn levels(&mut self) -> Result<u8, Error> {
        Ok(self.read(0x31)? & self.owned)
    }
    /// Snapshot only caller-owned sticky monitor reasons. A read does not clear the register.
    pub fn pending(&mut self, owned: u8) -> Result<u8, Error> {
        Ok(self.read(0x37)? & owned & self.owned)
    }
    /// W1C the subset previously observed by this owner. Never read/modify/write W1C.
    pub fn acknowledge(&mut self, observed: u8) -> Result<(), Error> {
        let observed = observed & self.owned;
        if observed == 0 {
            return Ok(());
        }
        self.write(0x36, observed)
    }
}
/// Classify a latched pad only if the active IRQ group is exclusively PMU_GPIO.
/// A stale pin bit from a different shared interrupt cannot authorize FIFO-only handling.
pub fn monitor_source(mut read: impl FnMut(u8) -> Option<u8>) -> Option<u8> {
    if read(0x4c)? != 0 || read(0x4d)? != 0x20 {
        return None;
    }
    read(0x37).filter(|&value| value != 0)
}
/// Result of servicing a single owned PMU monitor while IRQ5 remains enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorDispatch {
    /// Only the requested pad was pending. Both the peripheral and CPU were serviced.
    Handled,
    /// Nothing was acknowledged. The snapshot is absent for a busy port or ambiguous group.
    Deferred(Option<u8>),
    /// The requested pad was acknowledged, but at least one peripheral reason remains.
    PendingAfterAck,
}

/// Try one W1C only for an exclusive, exactly matching pad under the dispatcher's
/// serialization. Clear the old CPU pend after W1C, then check the live pad and both
/// groups. IRQ5 stays enabled so a later edge pends across exception return.
/// Two pulses on the same sticky pad can coalesce. At most seven PMU exchanges.
///
/// # Errors
/// Returns the first write or subsequent verification error. The dispatcher must
/// retain it, mask IRQ5 and stop acknowledgements until explicit recovery.
pub fn acknowledge_only(
    pin: Pin,
    mut exchange: impl FnMut(u8, Option<u8>) -> Option<u8>,
    clear_cpu_pending: impl FnOnce(),
) -> Result<MonitorDispatch, Error> {
    let raw = monitor_source(|reg| exchange(reg, None));
    if raw != Some(pin.mask()) {
        return Ok(MonitorDispatch::Deferred(raw));
    }
    exchange(0x36, Some(pin.mask())).ok_or(Error::Write(0x36))?;
    clear_cpu_pending();
    for register in [0x37, 0x4c, 0x4d] {
        if exchange(register, None).ok_or(Error::Read(register))? != 0 {
            return Ok(MonitorDispatch::PendingAfterAck);
        }
    }
    Ok(MonitorDispatch::Handled)
}

/// Shared IRQ5 dispatcher. Only its board-wide owner manipulates the NVIC line.
pub trait SharedVector {
    fn clear_cpu_pending(&mut self);
    fn status(&mut self, high: bool) -> Option<u8>;
    fn enable(&mut self);
}
/// Once every PMU client had a chance to handle its source, discard the *old CPU* pend,
/// then check both live peripheral status bytes. Never clear another peripheral's flags.
/// Nonzero returns the remaining bitmap, keeping IRQ5 masked. Error likewise keeps it
/// masked. A source after this check can pend again across the enable instruction.
pub fn finish_dispatch(vector: &mut impl SharedVector) -> Result<u16, Error> {
    vector.clear_cpu_pending();
    let low = vector.status(false).ok_or(Error::Read(0x4c))?;
    let high = vector.status(true).ok_or(Error::Read(0x4d))?;
    let pending = u16::from_le_bytes([low, high]);
    if pending == 0 {
        vector.enable();
    }
    Ok(pending)
}
#[cfg(target_arch = "arm")]
pub mod hardware {
    use super::{Access, DataLatch, Pin, Pins};
    use fr802x_common::pmu;
    /// Ownership token for the foreground configuration path.
    struct Bus<'a>(&'a DataLatch);
    /// Independently movable IRQ monitor capability for the claimed pad mask.
    #[derive(Debug)]
    pub struct MonitorPeek(u8);

    /// # Safety
    /// Reserve the specific pads, aliases and their monitor configuration for this owner
    /// on FR8026D. Keep GPIO/FRSPIM clocks available in every mode where these handles
    /// run. All FRSPIM clients use the same critical section. Serialize all GPIO/PMU
    /// configuration and ADC clock changes in one foreground; no ISR may change these
    /// registers. The board-wide dispatcher owns IRQ5 and the other interrupt sources.
    /// Pass the shared authoritative latch for all active PMU GPIO_DATA writers. Set it to
    /// unknown if its value cannot be established without disturbing unrelated outputs.
    pub unsafe fn claim(owned: u8, latch: &DataLatch) -> (Pins<impl Access + '_>, MonitorPeek) {
        (
            Pins {
                bus: Bus(latch),
                owned: owned & 0x38,
            },
            MonitorPeek(owned & 0x38),
        )
    }
    /// IRQ-side line mask and exclusive foreground rearm capability.
    #[derive(Debug)]
    pub struct IrqEntry(());
    /// Foreground owner of the shared IRQ5 rearm operation.
    #[derive(Debug)]
    pub struct Dispatcher(());
    /// # Safety
    /// Install exactly one board-wide IRQ5 dispatcher. Share it with all PMU clients,
    /// including RTC and timers. All asynchronous line reasons must remain represented in
    /// peripheral status until serviced. The foreground must run promptly while masked.
    /// Keep FRSPIM clocked for status reads, with the same serialization as claim().
    pub unsafe fn claim_irq5() -> (IrqEntry, Dispatcher) {
        (IrqEntry(()), Dispatcher(()))
    }
    fn nvic_write(address: usize) {
        // SAFETY: IRQ5 is the FR8026D PMU line and this capability owns that single NVIC bit.
        unsafe {
            core::ptr::write_volatile(address as *mut u32, 1 << 5);
            core::arch::asm!("dsb", "isb", options(nostack, preserves_flags));
        }
    }
    impl IrqEntry {
        /// Service one claimed pad while IRQ5 stays enabled. The dispatcher serializes
        /// the whole call against its foreground pending/acknowledge sequence, and
        /// qualifies clocks and latency for up to seven bounded FRSPIM exchanges.
        ///
        /// # Errors
        /// Rejects unclaimed pads before I/O. Propagates an uncertain W1C or failed verification.
        pub fn acknowledge_only(
            &mut self,
            monitor: &mut MonitorPeek,
            pin: Pin,
        ) -> Result<super::MonitorDispatch, super::Error> {
            if monitor.0 & pin.mask() == 0 {
                return Err(super::Error::Unowned(pin));
            }
            super::acknowledge_only(
                pin,
                |r, v| {
                    // SAFETY: claim reserves these pads and the shared serial clock. exchange
                    // serializes transactions; this IRQ owner writes only its observed W1C bit.
                    unsafe { pmu::exchange(r, v.map(u32::from)) }.map(|value| value as u8)
                },
                || nvic_write(0xe000_e280),
            )
        }
        /// Mask only IRQ5 to avoid repeated exception entry before deferred W1C.
        pub fn defer(&mut self) {
            nvic_write(0xe000_e180);
        }
    }
    impl super::SharedVector for Dispatcher {
        fn clear_cpu_pending(&mut self) {
            nvic_write(0xe000_e280)
        }
        fn status(&mut self, high: bool) -> Option<u8> {
            // SAFETY: the single dispatcher owns serialized PMU status observation.
            unsafe { pmu::exchange(0x4c + u8::from(high), None) }.map(|v| v as u8)
        }
        fn enable(&mut self) {
            nvic_write(0xe000_e100)
        }
    }
    impl MonitorPeek {
        /// Return the current sticky bitmap, or None if the serial port is busy or times out.
        /// The read transaction is serialized with every foreground exchange.
        pub fn pending(&mut self) -> Option<u8> {
            super::monitor_source(|register| {
                // SAFETY: claim covers the serial clock, peripheral and critical section.
                unsafe { pmu::exchange(register, None) }.map(|n| n as u8)
            })
        }
    }
    impl Access for Bus<'_> {
        fn latch(&self) -> &DataLatch {
            self.0
        }
        fn read(&mut self, r: u8) -> Option<u8> {
            // SAFETY: the sole foreground owner holds the clocks. Access is serialized in exchange.
            unsafe { pmu::exchange(r, None) }.map(|n| n as u8)
        }
        fn write(&mut self, r: u8, v: u8) -> bool {
            // SAFETY: this owner's foreground may write the reserved configuration bits.
            unsafe { pmu::exchange(r, Some(u32::from(v))) }.is_some()
        }
        fn float_alias(&mut self, pin: Pin) -> bool {
            let gpio = match pin {
                Pin::Pp4 => crate::gpio::Pin::Pc2,
                Pin::Pp5 => crate::gpio::Pin::Pc3,
                Pin::Pp3 => return true,
            };
            // SAFETY: claim owns both PMU pad and bonded GPIO alias; no concurrent reconfiguration.
            unsafe { crate::gpio::float_analog(gpio) }.is_ok()
        }
    }
}
