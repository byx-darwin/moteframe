//! Const validation of declared board resources on the FR8029DP QFN68.
//!
//! Pad groups follow Freqchip FR8029D/FR8029DP QFN68 reference drawing V1.2,
//! sheet 2, and the FR802x/FR803x V1.5 GPIO alternate-function table.
//! Timer, DMA and interrupt limits follow the `FR802x` SDK v0.3.6 headers.

/// Logical GPIO pad. Only pads bonded out as GPIO in the QFN68 are available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pad {
    /// Port A position.
    A(u8),
    /// Port B position.
    B(u8),
    /// Port C position.
    C(u8),
}

impl Pad {
    /// One-based package pin number, or `None` for an unbonded GPIO position.
    #[must_use]
    pub const fn package_pin(self) -> Option<u8> {
        match self {
            Self::A(index @ 0..=15) => Some(index + 3),
            Self::B(index @ 0..=7) => Some(index + 19),
            Self::B(index @ 14..=15) => Some(index + 13),
            Self::C(index @ 0..=15) => Some(index + 29),
            _ => None,
        }
    }
}

/// Peripheral instances used by the display and qualification paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Block {
    /// SPI0 controller.
    Spi0,
    /// I²C0 controller.
    I2c0,
    /// Native USB controller.
    Usb,
    /// UART2, including the programming route.
    Uart2,
    /// Parallel display controller.
    Display,
    /// Flash XIP controller.
    Qspi0,
    /// PSRAM XIP controller.
    Qspi1,
    /// PWM controller and its shared clock and group resources.
    Pwm,
}

/// A resource with a single configured owner in a board profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    /// GPIO pad including alternative functions on that pad.
    Pad(Pad),
    /// Peripheral instance, independent of alternate pin routing.
    Block(Block),
    /// Hardware timer number, TIMER0 through TIMER4.
    Timer(u8),
    /// Main DMA channel number, 0 through 3.
    DmaChannel(u8),
    /// External NVIC interrupt number. Claim a shared vector once at its dispatcher.
    Interrupt(u8),
}

impl Resource {
    const fn key(self) -> Option<u8> {
        // Use disjoint ranges for the package pins and each peripheral namespace.
        match self {
            Self::Pad(pad) => pad.package_pin(),
            Self::Block(block) => Some(64 + block as u8),
            Self::Timer(number @ 0..=4) => Some(80 + number),
            Self::DmaChannel(number @ 0..=3) => Some(88 + number),
            Self::Interrupt(number @ (0..=5 | 7..=41 | 43..=49)) => Some(96 + number),
            _ => None,
        }
    }
}

/// Named resources reserved by one board component.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim<'a> {
    owner: &'a str,
    resources: &'a [Resource],
}

impl<'a> Claim<'a> {
    /// Create a reservation label and its exclusive resources.
    #[must_use]
    pub const fn new(owner: &'a str, resources: &'a [Resource]) -> Self {
        Self { owner, resources }
    }
}

/// First invalid or overlapping resource in declaration order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict<'a> {
    /// The resource does not exist in the QFN68/SDK map.
    Unavailable {
        /// Claim that requested it.
        owner: &'a str,
        /// Invalid resource.
        resource: Resource,
    },
    /// A pad, peripheral, timer, DMA channel or vector was reserved twice.
    Overlap {
        /// Duplicate resource.
        resource: Resource,
        /// Earlier claim.
        first: &'a str,
        /// Claim where the duplicate occurred.
        second: &'a str,
    },
}

/// Check all declarations, including duplicates within one piece of the board.
///
/// Evaluate this in a `const` assertion next to product pin configuration.
/// Declare a shared bus or IRQ at its single owner and attach clients there.
/// The checker inspects declarations only and performs no register access.
///
/// Use the same declaration for either runtime.
///
/// ```
/// use fr8029dp_chip::board_resources::{Claim, I2c0Pb0Pb1Route, SWD, validate};
///
/// const TOUCH: I2c0Pb0Pb1Route = I2c0Pb0Pb1Route;
/// const CLAIMS: &[Claim<'_>] = &[
///     Claim::new("touch", &TOUCH.resources()),
///     Claim::new("debugger", &SWD),
/// ];
/// const _: () = assert!(validate(CLAIMS).is_ok());
/// ```
///
/// A duplicate stops this check during constant evaluation.
///
/// ```compile_fail,E0080
/// use fr8029dp_chip::board_resources::{Claim, I2c0Pa0Pa1Route, UsbRoute, validate};
///
/// const TOUCH: I2c0Pa0Pa1Route = I2c0Pa0Pa1Route;
/// const CLAIMS: &[Claim<'_>] = &[
///     Claim::new("touch", &TOUCH.resources()),
///     Claim::new("USB", &UsbRoute::Pa0Pa1.resources()),
/// ];
/// const _: () = assert!(validate(CLAIMS).is_ok());
/// ```
///
/// # Errors
/// Returns the first unavailable resource or overlap with its owner labels.
pub const fn validate<'a>(claims: &[Claim<'a>]) -> Result<(), Conflict<'a>> {
    let mut claim_index = 0;
    while claim_index < claims.len() {
        let claim = &claims[claim_index];
        let mut index = 0;
        while index < claim.resources.len() {
            let resource = claim.resources[index];
            let Some(key) = resource.key() else {
                return Err(Conflict::Unavailable {
                    owner: claim.owner,
                    resource,
                });
            };
            if let Some(first) = earlier_owner(claims, claim_index, index, key) {
                return Err(Conflict::Overlap {
                    resource,
                    first,
                    second: claim.owner,
                });
            }
            index += 1;
        }
        claim_index += 1;
    }
    Ok(())
}

const fn earlier_owner<'a>(
    claims: &[Claim<'a>],
    claim_index: usize,
    resource_index: usize,
    key: u8,
) -> Option<&'a str> {
    let mut earlier = 0;
    while earlier <= claim_index {
        let claim = &claims[earlier];
        let end = if earlier == claim_index {
            resource_index
        } else {
            claim.resources.len()
        };
        let mut index = 0;
        while index < end {
            if matches!(claim.resources[index].key(), Some(existing) if existing == key) {
                return Some(claim.owner);
            }
            index += 1;
        }
        earlier += 1;
    }
    None
}

/// Signal checked by a board route.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinFunction {
    /// Push-pull GPIO output.
    GpioOutput,
    /// SPI0 output clock.
    Spi0Sck,
    /// SPI0 data out.
    Spi0Mosi,
    /// PWM4 (group 1, channel 0) backlight.
    Pwm4,
}

/// A requested alternate function is unavailable on this pad.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnsupportedPad {
    /// Requested alternate function.
    pub function: PinFunction,
    /// Pad selected for the function.
    pub pad: Pad,
}

/// QFN68 push-pull output for signals such as panel chip select and D/C.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputGpioRoute(Pad);

impl OutputGpioRoute {
    /// Check that the pad is bonded out as GPIO.
    /// # Errors
    /// Rejects unbonded pad numbers.
    pub const fn new(pad: Pad) -> Result<Self, UnsupportedPad> {
        if pad.package_pin().is_none() {
            return Err(UnsupportedPad {
                function: PinFunction::GpioOutput,
                pad,
            });
        }
        Ok(Self(pad))
    }

    /// Reserve the same physical pad used by the GPIO claim.
    #[must_use]
    pub const fn resources(self) -> [Resource; 1] {
        [Resource::Pad(self.0)]
    }
}

#[cfg(all(feature = "gpio-output", target_arch = "arm"))]
#[path = "gpio_output.rs"]
mod gpio_output;
#[cfg(all(feature = "gpio-output", target_arch = "arm"))]
pub use gpio_output::{GpioOutput, GpioOutputError};

#[cfg(all(feature = "spi-master", target_arch = "arm"))]
#[path = "spi0_panel.rs"]
mod spi0_panel;
#[cfg(all(feature = "spi-master", target_arch = "arm"))]
pub use spi0_panel::Spi0SetupError;

/// QFN68 route for a write-only SPI0 panel with a separate GPIO chip select.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spi0WriteRoute {
    sck: Pad,
    mosi: Pad,
}

impl Spi0WriteRoute {
    /// Check that the selected pads can carry SPI0 SCK and MOSI.
    /// # Errors
    /// Returns the first unsupported signal and pad.
    pub const fn new(sck: Pad, mosi: Pad) -> Result<Self, UnsupportedPad> {
        if !matches!(sck, Pad::A(2 | 8 | 12) | Pad::B(0 | 4)) {
            return Err(UnsupportedPad {
                function: PinFunction::Spi0Sck,
                pad: sck,
            });
        }
        if !matches!(mosi, Pad::A(4 | 10 | 14) | Pad::B(2 | 6)) {
            return Err(UnsupportedPad {
                function: PinFunction::Spi0Mosi,
                pad: mosi,
            });
        }
        Ok(Self { sck, mosi })
    }

    /// Register the same two pads and SPI0 block used by the hardware claim.
    #[must_use]
    pub const fn resources(self) -> [Resource; 3] {
        [
            Resource::Block(Block::Spi0),
            Resource::Pad(self.sck),
            Resource::Pad(self.mosi),
        ]
    }
}

/// Claims the SPI0 block and its output clock and data pads for write-only use.
///
/// Both signals use alternate function 3. Add the board's GPIO CS/DC, reset,
/// backlight and optional interrupt pads as separate resources.
///
/// # Errors
/// Returns the first unsupported pin function.
pub const fn spi0_write_only(sck: Pad, mosi: Pad) -> Result<[Resource; 3], UnsupportedPad> {
    match Spi0WriteRoute::new(sck, mosi) {
        Ok(route) => Ok(route.resources()),
        Err(error) => Err(error),
    }
}

/// QFN68 pads that expose PWM4 on alternate function 5.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pwm4Route {
    /// PA4 (shared with SPI0 MOSI).
    Pa4,
    /// PB4 (shared with SPI0 SCK).
    Pb4,
    /// PC4 (shared with an external QSPI1 I/O route).
    Pc4,
}

impl Pwm4Route {
    /// Select a bonded pad with the PWM4 function.
    /// # Errors
    /// Rejects pads outside the supported PWM4 routes.
    pub const fn new(pad: Pad) -> Result<Self, UnsupportedPad> {
        match pad {
            Pad::A(4) => Ok(Self::Pa4),
            Pad::B(4) => Ok(Self::Pb4),
            Pad::C(4) => Ok(Self::Pc4),
            _ => Err(UnsupportedPad {
                function: PinFunction::Pwm4,
                pad,
            }),
        }
    }

    /// Reserve the PWM controller once and register the board's chosen pad.
    #[must_use]
    pub const fn resources(self) -> [Resource; 2] {
        let pad = match self {
            Self::Pa4 => Pad::A(4),
            Self::Pb4 => Pad::B(4),
            Self::Pc4 => Pad::C(4),
        };
        [Resource::Block(Block::Pwm), Resource::Pad(pad)]
    }
}

/// I²C0 routes supported by the Rust FR8029DP backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum I2c0Route {
    /// PA0 SCL and PA1 SDA.
    Pa0Pa1,
    /// PB0 SCL and PB1 SDA.
    Pb0Pb1,
}

impl I2c0Route {
    /// I²C0 instance and both alternate-function-2 pads.
    #[must_use]
    pub const fn resources(self) -> [Resource; 3] {
        let (scl, sda) = match self {
            Self::Pa0Pa1 => (Pad::A(0), Pad::A(1)),
            Self::Pb0Pb1 => (Pad::B(0), Pad::B(1)),
        };
        [
            Resource::Block(Block::I2c0),
            Resource::Pad(scl),
            Resource::Pad(sda),
        ]
    }
}

/// I²C0 on PA0/PA1, usable for both resource validation and the hardware claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct I2c0Pa0Pa1Route;

impl I2c0Pa0Pa1Route {
    /// Reserve the I²C0 instance and the PA0/PA1 pads.
    #[must_use]
    pub const fn resources(self) -> [Resource; 3] {
        I2c0Route::Pa0Pa1.resources()
    }
}

/// I²C0 on PB0/PB1, usable for both resource validation and the hardware claim.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct I2c0Pb0Pb1Route;

impl I2c0Pb0Pb1Route {
    /// Reserve the I²C0 instance and the PB0/PB1 pads.
    #[must_use]
    pub const fn resources(self) -> [Resource; 3] {
        I2c0Route::Pb0Pb1.resources()
    }
}

/// Native USB data-pair options on the QFN68 pin table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsbRoute {
    /// PA0 D+ and PA1 D−.
    Pa0Pa1,
    /// PA2 D+ and PA3 D−.
    Pa2Pa3,
    /// PB0 D+ and PB1 D−.
    Pb0Pb1,
    /// PB2 D+ and PB3 D−.
    Pb2Pb3,
    /// PC14 D+ and PC15 D−.
    Pc14Pc15,
}

impl UsbRoute {
    /// Native USB instance and the selected data pads.
    #[must_use]
    pub const fn resources(self) -> [Resource; 3] {
        let (dp, dm) = match self {
            Self::Pa0Pa1 => (Pad::A(0), Pad::A(1)),
            Self::Pa2Pa3 => (Pad::A(2), Pad::A(3)),
            Self::Pb0Pb1 => (Pad::B(0), Pad::B(1)),
            Self::Pb2Pb3 => (Pad::B(2), Pad::B(3)),
            Self::Pc14Pc15 => (Pad::C(14), Pad::C(15)),
        };
        [
            Resource::Block(Block::Usb),
            Resource::Pad(dp),
            Resource::Pad(dm),
        ]
    }
}

/// Reference SWCLK (PB6) and SWDIO (PB7).
pub const SWD: [Resource; 2] = [Resource::Pad(Pad::B(6)), Resource::Pad(Pad::B(7))];

/// UART2 instance and programming RX (PC10) and TX (PC11).
pub const PROGRAM_UART2: [Resource; 3] = [
    Resource::Block(Block::Uart2),
    Resource::Pad(Pad::C(10)),
    Resource::Pad(Pad::C(11)),
];

#[cfg(all(
    target_arch = "arm",
    any(
        feature = "spi-master",
        feature = "pwm-backlight",
        feature = "gpio-output"
    )
))]
#[allow(unsafe_code)]
pub(crate) mod output_pads {
    use super::Pad;

    fn base_and_pin(pad: Pad) -> (usize, u8) {
        match pad {
            Pad::A(pin) => (0xe005_2000, pin),
            Pad::B(pin) => (0xe005_2030, pin),
            Pad::C(pin) => (0xe005_2060, pin),
        }
    }

    fn mux_field(port: usize, pin: u8) -> (usize, u8) {
        (port + 0x1c + usize::from(pin / 8) * 4, (pin % 8) * 4)
    }

    #[cfg(feature = "gpio-output")]
    pub(crate) fn gpio_push_pull(pad: Pad) -> bool {
        let (port, pin) = base_and_pin(pad);
        let (mux, shift) = mux_field(port, pin);
        read(mux) & (15 << shift) == 0 && read(port + 0x2c) & (1 << pin) == 0
    }

    struct Field {
        address: usize,
        mask: u32,
        desired: u32,
        initial: u32,
    }

    impl Field {
        fn snapshot(address: usize, mask: u32, desired: u32) -> Self {
            Self {
                address,
                mask,
                desired,
                initial: read(address) & mask,
            }
        }

        fn matches(&self) -> bool {
            read(self.address) & self.mask == self.desired
        }

        fn apply(&self, value: u32) {
            let previous = read(self.address);
            // SAFETY: The validated pad map yields aligned output-pad registers.
            unsafe { (self.address as *mut u32).write_volatile((previous & !self.mask) | value) };
        }
    }

    struct Settings {
        electrical: [Field; 3],
        mux: Field,
    }

    /// Verify the electrical settings before exposing the peripheral on its pads.
    /// The caller serializes access to the pad registers.
    /// On a failed readback, restore the modified fields in reverse order.
    pub(crate) fn configure<const N: usize>(pads: [Pad; N], function: u32) -> bool {
        if pads.iter().any(|pad| pad.package_pin().is_none()) {
            return false;
        }
        let fields = pads.map(|pad| {
            let (port, pin) = base_and_pin(pad);
            let bit = 1 << pin;
            let (mux, shift) = mux_field(port, pin);
            let input = if function == 0 { 0 } else { bit };
            Settings {
                electrical: [
                    Field::snapshot(port + 0x08, bit, 0),
                    Field::snapshot(port + 0x28, bit, input),
                    Field::snapshot(port + 0x2c, bit, 0),
                ],
                mux: Field::snapshot(mux, 15 << shift, function << shift),
            }
        });
        for field in fields.iter().flat_map(|settings| &settings.electrical) {
            field.apply(field.desired);
        }
        if fields
            .iter()
            .flat_map(|settings| &settings.electrical)
            .all(Field::matches)
        {
            for settings in &fields {
                settings.mux.apply(settings.mux.desired);
            }
            if fields.iter().all(|settings| settings.mux.matches()) {
                return true;
            }
            for settings in fields.iter().rev() {
                settings.mux.apply(settings.mux.initial);
            }
        }
        for field in fields
            .iter()
            .rev()
            .flat_map(|settings| settings.electrical.iter().rev())
        {
            field.apply(field.initial);
        }
        false
    }

    fn read(address: usize) -> u32 {
        // SAFETY: All addresses come from the aligned pad register map above.
        unsafe { (address as *const u32).read_volatile() }
    }
}
