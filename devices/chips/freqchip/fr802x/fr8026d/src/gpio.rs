//! GPIO on the eighteen bonded FR8026D QFN32 digital pads.
//!
//! Board code reserves each physical pad across its peripheral, GPIO and PMU
//! functions. Before using PC2 or PC3, release its PMU output alias (PP4
//! or PP5). Disable any previous peripheral driving the pad.

/// A bonded digital GPIO. The package pinout is FR8026D QFN32 reference design V1.1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Pin {
    /// PA14.
    Pa14 = 14,
    /// PA15.
    Pa15 = 15,
    /// PB0.
    Pb0 = 16,
    /// PB1.
    Pb1 = 17,
    /// PB2.
    Pb2 = 18,
    /// PB3.
    Pb3 = 19,
    /// PB4.
    Pb4 = 20,
    /// PB5.
    Pb5 = 21,
    /// PB6, also SWCLK.
    Pb6 = 22,
    /// PB7, also SWDIO.
    Pb7 = 23,
    /// PC0.
    Pc0 = 32,
    /// PC1.
    Pc1 = 33,
    /// PC2, sharing its package pad with PP4.
    Pc2 = 34,
    /// PC3, sharing its package pad with PP5.
    Pc3 = 35,
    /// PC10, also the default UART download RX.
    Pc10 = 42,
    /// PC11, also the default UART download TX.
    Pc11 = 43,
    /// PC12.
    Pc12 = 44,
    /// PC13.
    Pc13 = 45,
}

/// The GPIO controller kept its output lock set after the keyed unlock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputLocked;

/// Readback failure while initializing or updating an exclusively owned output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputError {
    /// The target output's lock bit is still set.
    Locked,
    /// Its output latch does not contain the requested value.
    Latch,
    /// The pad could not be released before preloading or changing its configuration.
    StillDriving,
    /// The pad multiplexer did not select GPIO.
    Mux,
    /// The pin's output driver is disabled.
    Released,
}

/// Exclusive reservation of a package pad and its GPIO function.
#[cfg(target_arch = "arm")]
#[derive(Debug)]
pub struct OutputPad(Pin);

/// Push-pull output that verified the initial latch before enabling its driver.
#[cfg(target_arch = "arm")]
#[derive(Debug)]
pub struct OutputPin(Pin);

#[cfg(target_arch = "arm")]
impl OutputPad {
    /// Reserve a single pin without changing hardware.
    /// # Safety
    /// On FR8026D, own the physical pad, GPIO function and its clocks until the
    /// reservation and any resulting output are dropped. Release PMU/peripheral
    /// aliases first. Serialize shared clock, pad and GPIO configuration against
    /// IRQs and other users. Keep the clock running while the output is in use.
    /// Only request levels that are electrically safe on this pad.
    #[must_use]
    pub unsafe fn reserve(pin: Pin) -> Self {
        Self(pin)
    }
    /// Return the physical pin so board code can check wiring before configuration.
    #[must_use]
    pub const fn pin(&self) -> Pin {
        self.0
    }

    /// Preload the requested level while released, verify GPIO selection and enable the output.
    /// # Errors
    /// A lock or failed latch/readback prevents handing out an initialized output.
    pub fn enable(self, high: bool) -> Result<OutputPin, OutputError> {
        hardware::enable_owned(self.0, high)?;
        Ok(OutputPin(self.0))
    }
}
#[cfg(target_arch = "arm")]
impl OutputPin {
    /// Drive the atomic set/clear latch and verify the output register.
    /// # Errors
    /// Returns a locked, disabled or mismatching output. The pin voltage still
    /// depends on the external load. Do not automatically retry uncertain writes.
    pub fn set(&mut self, high: bool) -> Result<(), OutputError> {
        hardware::drive_owned(self.0, high)
    }
}

#[cfg(any(test, target_arch = "arm"))]
mod hardware {
    use super::{OutputError, OutputLocked, Pin};

    pub(crate) trait RegisterIo {
        fn read(&self, address: usize) -> u32;
        fn write(&mut self, address: usize, value: u32);

        fn update(&mut self, address: usize, clear: u32, set: u32) {
            self.write(address, (self.read(address) & !clear) | set);
        }
    }

    impl Pin {
        fn bank(self) -> usize {
            self as usize >> 4
        }
        fn bit(self) -> u32 {
            1 << (self as u8 & 15)
        }
        fn gpio(self) -> usize {
            0x5001_0000 + self.bank() * 0x10_0000
        }
        fn pads(self) -> usize {
            0xe005_2000 + self.bank() * 0x30
        }
        fn mux_field(self) -> (usize, usize) {
            let number = self as usize & 15;
            (self.pads() + 0x1c + (number / 8) * 4, (number % 8) * 4)
        }
        fn select(self, io: &mut impl RegisterIo, function: u32) {
            let (address, shift) = self.mux_field();
            io.update(address, 15 << shift, function << shift);
        }
        fn gpio_selected(self, io: &impl RegisterIo) -> bool {
            let (address, shift) = self.mux_field();
            io.read(address) & (15 << shift) == 0
        }
    }

    pub(super) enum Mode {
        Input,
        Output(bool),
        #[cfg(any(feature = "touchkey", feature = "pc1-adc", feature = "pmu-pins"))]
        Analog,
    }

    fn release(io: &mut impl RegisterIo, pin: Pin) -> Result<(), OutputLocked> {
        let gpio = pin.gpio();
        let bit = pin.bit();
        // The parent APB clock must run before accessing the GPIO bank.
        io.update(0xe005_300c, 0, 1 << (6 + pin.bank()));
        io.update(
            0xe005_3024 + pin.bank() * 12,
            0,
            if pin.bank() == 0 { 2 } else { 4 },
        );
        let lock = gpio + 0x18;
        if io.read(lock) & bit != 0 {
            io.update(lock, bit, 1 << 16);
            if io.read(lock) & bit != 0 {
                return Err(OutputLocked);
            }
        }

        io.update(gpio, 0, bit); // release before latching or changing the mux
        Ok(())
    }

    fn prepare(io: &mut impl RegisterIo, pin: Pin, mode: Mode) {
        let bit = pin.bit();
        let gpio = pin.gpio();
        let pads = pin.pads();
        io.update(gpio + 0x1c, bit, 0); // mask the previous GPIO interrupt
        if let Mode::Output(high) = mode {
            write_latch(io, pin, high);
        }
        io.update(pads + 0x08, bit, 0); // no pull
        io.update(pads + 0x2c, bit, 0); // no open drain
        io.update(
            pads + 0x28,
            bit,
            if matches!(mode, Mode::Input) { bit } else { 0 },
        );
        pin.select(io, 0);
    }

    pub(super) fn configure(
        io: &mut impl RegisterIo,
        pin: Pin,
        mode: Mode,
    ) -> Result<(), OutputLocked> {
        let driven = matches!(mode, Mode::Output(_));
        release(io, pin)?;
        #[cfg(any(feature = "pmu-pins", feature = "pc1-adc", feature = "touchkey"))]
        if matches!(mode, Mode::Analog) {
            if io.read(pin.gpio()) & pin.bit() == 0 {
                return Err(OutputLocked);
            }
            prepare(io, pin, mode);
            let pad = pin.pads();
            let bit = pin.bit();
            let gpio_selected = pin.gpio_selected(io);
            if (io.read(pad + 8) | io.read(pad + 0x28) | io.read(pad + 0x2c)) & bit != 0
                || !gpio_selected
            {
                return Err(OutputLocked);
            }
            return Ok(());
        }
        prepare(io, pin, mode);
        if driven {
            io.update(pin.gpio(), pin.bit(), 0);
        }
        Ok(())
    }

    fn check_latch(io: &impl RegisterIo, pin: Pin, high: bool) -> Result<(), OutputError> {
        if (io.read(pin.gpio() + 0x08) & pin.bit() != 0) == high {
            Ok(())
        } else {
            Err(OutputError::Latch)
        }
    }

    pub(super) fn verified_output(
        io: &mut impl RegisterIo,
        pin: Pin,
        high: bool,
    ) -> Result<(), OutputError> {
        release(io, pin).map_err(|_| OutputError::Locked)?;
        if io.read(pin.gpio()) & pin.bit() == 0 {
            return Err(OutputError::StillDriving);
        }
        prepare(io, pin, Mode::Output(high));
        check_latch(io, pin, high)?;
        if !pin.gpio_selected(io) {
            return Err(OutputError::Mux);
        }
        io.update(pin.gpio(), pin.bit(), 0);
        if io.read(pin.gpio()) & pin.bit() != 0 {
            return Err(OutputError::Released);
        }
        Ok(())
    }

    pub(super) fn drive_verified(
        io: &mut impl RegisterIo,
        pin: Pin,
        high: bool,
    ) -> Result<(), OutputError> {
        if io.read(pin.gpio() + 0x18) & pin.bit() != 0 {
            return Err(OutputError::Locked);
        }
        if io.read(pin.gpio()) & pin.bit() != 0 {
            return Err(OutputError::Released);
        }
        write_latch(io, pin, high);
        check_latch(io, pin, high)
    }

    #[cfg(target_arch = "arm")]
    pub(super) fn enable_owned(pin: Pin, high: bool) -> Result<(), OutputError> {
        verified_output(&mut Mmio, pin, high)
    }

    #[cfg(target_arch = "arm")]
    pub(super) fn drive_owned(pin: Pin, high: bool) -> Result<(), OutputError> {
        drive_verified(&mut Mmio, pin, high)
    }

    fn write_latch(io: &mut impl RegisterIo, pin: Pin, high: bool) {
        io.write(pin.gpio() + if high { 0x10 } else { 0x14 }, pin.bit());
    }

    #[cfg(feature = "pwm")]
    pub(super) fn select_pwm4(io: &mut impl RegisterIo) {
        let pin = crate::pwm::PIN;
        io.update(pin.pads() + 0x28, 0, pin.bit());
        pin.select(io, 5);
    }

    #[cfg(target_arch = "arm")]
    struct Mmio;

    #[cfg(target_arch = "arm")]
    impl RegisterIo for Mmio {
        fn read(&self, address: usize) -> u32 {
            // SAFETY: All addresses originate from fixed FR802x register blocks
            // and a bonded pin. The public caller owns the target peripherals.
            unsafe { core::ptr::read_volatile(address as *const u32) }
        }

        fn write(&mut self, address: usize, value: u32) {
            // SAFETY: Only aligned GPIO, pad, and clock registers are written.
            unsafe { core::ptr::write_volatile(address as *mut u32, value) }
        }
    }

    /// Configure a push-pull output. The latch is written before the pad drives.
    ///
    /// # Safety
    /// Own the physical pad (including PMU aliases), its previous function and
    /// GPIO. The initial voltage must be safe. Serialize shared clock, pad and
    /// GPIO register updates against interrupts and other users.
    #[cfg(target_arch = "arm")]
    pub unsafe fn configure_output(pin: Pin, high: bool) -> Result<(), OutputLocked> {
        configure(&mut Mmio, pin, Mode::Output(high))
    }

    /// Drive an initialized output through its atomic set/clear latch.
    ///
    /// # Safety
    /// Own this configured output and keep its clocks enabled.
    #[cfg(target_arch = "arm")]
    pub unsafe fn set_output(pin: Pin, high: bool) {
        write_latch(&mut Mmio, pin, high);
    }

    /// Configure an unpulled digital input.
    ///
    /// # Safety
    /// Own the physical pad (including PMU aliases), its previous function and
    /// GPIO. Serialize shared clock, pad and GPIO register updates.
    #[cfg(target_arch = "arm")]
    pub unsafe fn configure_input(pin: Pin) -> Result<(), OutputLocked> {
        configure(&mut Mmio, pin, Mode::Input)
    }

    /// Sample an initialized digital input.
    ///
    /// # Safety
    /// Own this configured digital input and keep its clocks enabled.
    #[cfg(target_arch = "arm")]
    pub unsafe fn read_input(pin: Pin) -> bool {
        Mmio.read(pin.gpio() + 4) & pin.bit() != 0
    }

    #[cfg(all(
        any(feature = "touchkey", feature = "pc1-adc", feature = "pmu-pins"),
        target_arch = "arm"
    ))]
    pub(crate) unsafe fn float_analog(pin: Pin) -> Result<(), OutputLocked> {
        configure(&mut Mmio, pin, Mode::Analog)
    }

    #[cfg(all(feature = "pwm", target_arch = "arm"))]
    pub(crate) unsafe fn route_pwm4() {
        select_pwm4(&mut Mmio);
    }
}

#[cfg(all(
    any(feature = "touchkey", feature = "pc1-adc", feature = "pmu-pins"),
    target_arch = "arm"
))]
pub(crate) use hardware::float_analog;
#[cfg(all(feature = "pwm", target_arch = "arm"))]
pub(crate) use hardware::route_pwm4;
#[cfg(target_arch = "arm")]
pub use hardware::{configure_input, configure_output, read_input, set_output};

#[cfg(test)]
mod tests {
    extern crate std;
    use super::hardware::*;
    use super::*;
    use std::{collections::BTreeMap, vec::Vec};

    #[derive(Default)]
    struct Registers {
        values: BTreeMap<usize, u32>,
        writes: Vec<(usize, u32)>,
        stuck_lock: bool,
        stuck_release: bool,
        ignored_mux: Option<usize>,
        follow_latch: bool,
    }

    impl RegisterIo for Registers {
        fn read(&self, address: usize) -> u32 {
            self.values.get(&address).copied().unwrap_or(0)
        }
        fn write(&mut self, address: usize, value: u32) {
            self.writes.push((address, value));
            if self.stuck_lock && address == 0x5011_0018 {
                return;
            }
            if self.stuck_release && address == 0x5021_0000 {
                return;
            }
            if self.ignored_mux == Some(address) {
                return;
            }
            if self.follow_latch && matches!(address, 0x5021_0010 | 0x5021_0014) {
                let old = self.read(0x5021_0008);
                self.values.insert(
                    0x5021_0008,
                    if address == 0x5021_0010 {
                        old | value
                    } else {
                        old & !value
                    },
                );
            }
            self.values.insert(address, value);
        }
    }

    #[cfg(feature = "pmu-pins")]
    #[test]
    fn passive_alias_rejects_a_still_driven_pc_pad_before_changing_mux() {
        let mut io = Registers {
            stuck_release: true,
            ..Registers::default()
        };
        for pin in [Pin::Pc2, Pin::Pc3] {
            assert_eq!(configure(&mut io, pin, Mode::Analog), Err(OutputLocked));
            assert!(!io.writes.iter().any(|w| w.0 == 0xe005_207c));
        }
    }

    #[test]
    fn owned_output_verifies_idle_before_drive_and_each_atomic_latch_write() {
        let mut io = Registers::default();
        let pin = Pin::Pc13;
        assert_eq!(verified_output(&mut io, pin, true), Err(OutputError::Latch));
        assert_eq!(io.read(0x5021_0000), 1 << 13);
        io.values.insert(0x5021_0008, 1 << 13);
        assert_eq!(verified_output(&mut io, pin, true), Ok(()));
        assert_eq!(io.read(0x5021_0000), 0);
        // Register fixture retains ODR to model an ignored clear.
        assert_eq!(drive_verified(&mut io, pin, false), Err(OutputError::Latch));
        assert_eq!(io.writes.last(), Some(&(0x5021_0014, 1 << 13)));
        io.values.insert(0x5021_0000, 1 << 13);
        let writes = io.writes.len();
        assert_eq!(
            drive_verified(&mut io, pin, true),
            Err(OutputError::Released)
        );
        assert_eq!(io.writes.len(), writes);
    }

    #[test]
    fn verified_output_requires_release_before_preloading_and_drives_only_its_own_bit() {
        let mut io = Registers {
            stuck_release: true,
            follow_latch: true,
            ..Default::default()
        };
        assert_eq!(
            verified_output(&mut io, Pin::Pc13, true),
            Err(OutputError::StillDriving)
        );
        assert!(!io.writes.iter().any(|&(a, _)| a == 0x5021_0010));
        io.stuck_release = false;
        io.values.insert(0x5021_0008, 1);
        assert_eq!(verified_output(&mut io, Pin::Pc13, true), Ok(()));
        assert_eq!(io.read(0x5021_0008), 1 | (1 << 13));
        assert_eq!(drive_verified(&mut io, Pin::Pc13, false), Ok(()));
        assert_eq!(io.read(0x5021_0008), 1);
        io.values.insert(0x5021_0018, 1 << 13);
        let count = io.writes.len();
        assert_eq!(
            drive_verified(&mut io, Pin::Pc13, true),
            Err(OutputError::Locked)
        );
        assert_eq!(io.writes.len(), count);
    }

    #[test]
    fn verified_output_keeps_driver_released_when_pad_mux_write_is_ignored() {
        for high in [false, true] {
            let mut io = Registers {
                ignored_mux: Some(0xe005_2080),
                follow_latch: true,
                ..Default::default()
            };
            io.values.insert(0xe005_2080, 5 << 20);

            assert_eq!(
                verified_output(&mut io, Pin::Pc13, high),
                Err(OutputError::Mux)
            );
            assert_eq!(io.read(0x5021_0000), 1 << 13);
            assert!(!io.writes.contains(&(0x5021_0000, 0)));
        }
    }

    #[test]
    fn output_unlocks_only_its_pin_and_latches_before_driving() {
        let mut io = Registers::default();
        io.values.insert(0x5011_0018, 0x90);
        io.values.insert(0xe005_204c, 0xffff_ffff);
        assert_eq!(configure(&mut io, Pin::Pb4, Mode::Output(true)), Ok(()));
        assert_eq!(io.read(0xe005_300c), 0x80);
        assert_eq!(io.read(0xe005_3030), 4);
        assert_eq!(io.read(0x5011_0018), 0x1_0080);
        assert_eq!(io.read(0xe005_204c), 0xfff0_ffff);
        let latch = io.writes.iter().position(|w| *w == (0x5011_0010, 0x10));
        let drive = io.writes.iter().position(|w| *w == (0x5011_0000, 0));
        assert!(matches!((latch, drive), (Some(l), Some(d)) if l < d));
    }

    #[test]
    fn a_persistent_lock_aborts_before_touching_latch_or_pads() {
        let mut io = Registers {
            stuck_lock: true,
            ..Default::default()
        };
        io.values.insert(0x5011_0018, 0x10);
        assert_eq!(
            configure(&mut io, Pin::Pb4, Mode::Output(false)),
            Err(OutputLocked)
        );
        assert_eq!(
            io.writes,
            [
                (0xe005_300c, 0x80),
                (0xe005_3030, 4),
                (0x5011_0018, 0x1_0000)
            ]
        );
    }

    #[test]
    fn input_on_pa15_uses_the_high_mux_and_preserves_other_pads() {
        let mut io = Registers::default();
        io.values.insert(0xe005_2020, u32::MAX);
        assert_eq!(configure(&mut io, Pin::Pa15, Mode::Input), Ok(()));
        assert_eq!(io.read(0xe005_300c), 1 << 6);
        assert_eq!(io.read(0xe005_3024), 2);
        assert_eq!(io.read(0x5001_0000), 0x8000);
        assert_eq!(io.read(0xe005_2020), 0x0fff_ffff);
        assert_eq!(io.read(0xe005_2028), 0x8000);
    }

    #[cfg(any(feature = "touchkey", feature = "pc1-adc", feature = "pmu-pins"))]
    #[test]
    fn touch_disables_the_previous_driver_and_mux_on_pc11() {
        let mut io = Registers::default();
        for register in [
            0xe005_2080,
            0xe005_2068,
            0xe005_2088,
            0xe005_208c,
            0x5021_001c,
        ] {
            io.values.insert(register, u32::MAX);
        }
        assert_eq!(configure(&mut io, Pin::Pc11, Mode::Analog), Ok(()));
        assert_eq!(io.read(0xe005_300c), 1 << 8);
        assert_eq!(io.read(0xe005_303c), 4);
        assert_eq!(io.read(0x5021_0000), 0x800);
        assert_eq!(io.read(0xe005_2080), 0xffff_0fff);
        for reg in [0xe005_2068, 0xe005_2088, 0xe005_208c, 0x5021_001c] {
            assert_eq!(io.read(reg), 0xffff_f7ff);
        }
    }

    #[cfg(feature = "pwm")]
    #[test]
    fn pwm4_selects_af5_on_pb4_preserving_the_rest_of_muxl() {
        let mut io = Registers::default();
        io.values.insert(0xe005_204c, 0xaaaa_aaaa);
        select_pwm4(&mut io);
        assert_eq!(io.read(0xe005_204c), 0xaaa5_aaaa);
        assert_eq!(io.read(0xe005_2058), 0x10);
    }
}
