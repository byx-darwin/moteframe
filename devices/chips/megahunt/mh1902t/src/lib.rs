//! MH1902T V1.4 package planning. No board wiring or MMIO is assumed.
#![no_std]
#![forbid(unsafe_code)]

pub mod peripherals;

/// Bonding option from the part number, independent of SRAM capacity.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Package {
    /// 68-pin QFN.
    Qfn68,
    /// 88-pin QFN. Check `IO_VCC` before driving PB2 through PB5.
    Qfn88,
}

/// Pads covered by the initial peripheral routes (tables 2-6 and 2-7).
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum Pad {
    /// PA0.
    Pa0,
    /// PA1.
    Pa1,
    /// PA4.
    Pa4,
    /// PA5.
    Pa5,
    /// PB0.
    Pb0,
    /// PB1.
    Pb1,
    /// PB2.
    Pb2,
    /// PB3.
    Pb3,
    /// PB4.
    Pb4,
    /// PB5.
    Pb5,
    /// PC4.
    Pc4,
    /// PC3.
    Pc3,
    /// PC2.
    Pc2,
    /// PC1.
    Pc1,
    /// PC0.
    Pc0,
    /// PB12.
    Pb12,
    /// PB13.
    Pb13,
    /// PB14.
    Pb14,
    /// PB15.
    Pb15,
    /// PC12.
    Pc12,
    /// PC13.
    Pc13,
    /// PC14.
    Pc14,
    /// PC15.
    Pc15,
    /// PD4.
    Pd4,
    /// PD5.
    Pd5,
    /// PC10.
    #[cfg(feature = "uart2")]
    Pc10,
}

impl Pad {
    /// Physical package pin, not a register index or board connector number.
    #[must_use]
    pub const fn number(self, package: Package) -> u8 {
        let (small, large) = match self {
            Self::Pa0 => (14, 18),
            Self::Pa1 => (15, 19),
            Self::Pa4 => (1, 1),
            Self::Pa5 => (2, 2),
            Self::Pb0 => (18, 22),
            Self::Pb1 => (19, 23),
            Self::Pb2 => (22, 26),
            Self::Pb3 => (23, 27),
            Self::Pb4 => (24, 28),
            Self::Pb5 => (25, 29),
            Self::Pc4 => (49, 63),
            Self::Pc3 => (50, 64),
            Self::Pc2 => (51, 65),
            Self::Pc1 => (52, 66),
            Self::Pc0 => (53, 67),
            Self::Pb12 => (27, 31),
            Self::Pb13 => (28, 32),
            Self::Pb14 => (29, 33),
            Self::Pb15 => (30, 34),
            Self::Pc12 => (38, 51),
            Self::Pc13 => (37, 50),
            Self::Pc14 => (36, 49),
            Self::Pc15 => (35, 48),
            Self::Pd4 => (20, 24),
            Self::Pd5 => (21, 25),
            #[cfg(feature = "uart2")]
            Self::Pc10 => (34, 43),
        };
        match package {
            Package::Qfn68 => small,
            Package::Qfn88 => large,
        }
    }
}

/// UART2 alternative, ordered RX then TX. Each pin needs its own ALT column,
/// so this pair cannot be represented by a single [`Route::alt`] value.
#[cfg(feature = "uart2")]
pub const UART2_PC10: [(Pad, u8); 2] = [(Pad::Pc10, 0), (Pad::Pc15, 3)];

/// A uniform mux selection. Debug/download routes also reserve their pads.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Route {
    /// UART0 RX, TX. Reserve for serial download where required.
    Uart0,
    /// UART1 RX, TX on PD4 and PD5.
    Uart1,
    /// UART2 RX, TX on PC13 and PC15.
    Uart2,
    /// TCK, TMS, TDO, TDI, TRST. Access depends on device security policy.
    Jtag,
    /// I²C0 SCL, SDA.
    I2c0,
    /// SPI0 SCK, CSN0, MOSI, MISO.
    Spi0,
    /// SPI1 CLK, CSN, MOSI, MISO.
    Spi1,
    /// SPI2 CLK, CSN, MOSI, MISO.
    Spi2,
    /// High-speed SPI3 CLK, CSN0, MOSI, MISO.
    Spi3,
    /// PWM0 on PB0.
    Pwm0Pb0,
    /// PWM1 on PB1.
    Pwm1Pb1,
    /// PWM2 on PB2.
    Pwm2Pb2,
    /// PWM3 on PB3.
    Pwm3Pb3,
    /// PWM4 on PB4.
    Pwm4Pb4,
    /// PWM5 on PB5.
    Pwm5Pb5,
    /// PWM4 on PA4.
    Pwm4Pa4,
    /// PWM5 on PA5.
    Pwm5Pa5,
}

impl Route {
    /// Pads in the signal order listed for this route.
    #[must_use]
    pub const fn pads(self) -> &'static [Pad] {
        match self {
            Self::Uart0 => &[Pad::Pa0, Pad::Pa1],
            Self::Uart1 => &[Pad::Pd4, Pad::Pd5],
            Self::Uart2 => &[Pad::Pc13, Pad::Pc15],
            Self::Spi1 => &[Pad::Pc13, Pad::Pc12, Pad::Pc14, Pad::Pc15],
            Self::Spi2 => &[Pad::Pb12, Pad::Pb13, Pad::Pb14, Pad::Pb15],
            Self::Jtag => &[Pad::Pc4, Pad::Pc3, Pad::Pc2, Pad::Pc1, Pad::Pc0],
            Self::I2c0 => &[Pad::Pb0, Pad::Pb1],
            Self::Spi0 | Self::Spi3 => &[Pad::Pb2, Pad::Pb3, Pad::Pb4, Pad::Pb5],
            Self::Pwm0Pb0 => &[Pad::Pb0],
            Self::Pwm1Pb1 => &[Pad::Pb1],
            Self::Pwm2Pb2 => &[Pad::Pb2],
            Self::Pwm3Pb3 => &[Pad::Pb3],
            Self::Pwm4Pb4 => &[Pad::Pb4],
            Self::Pwm5Pb5 => &[Pad::Pb5],
            Self::Pwm4Pa4 => &[Pad::Pa4],
            Self::Pwm5Pa5 => &[Pad::Pa5],
        }
    }

    const fn pwm(self) -> Option<u8> {
        match self {
            Self::Pwm0Pb0 => Some(0),
            Self::Pwm1Pb1 => Some(1),
            Self::Pwm2Pb2 => Some(2),
            Self::Pwm3Pb3 => Some(3),
            Self::Pwm4Pb4 | Self::Pwm4Pa4 => Some(4),
            Self::Pwm5Pb5 | Self::Pwm5Pa5 => Some(5),
            _ => None,
        }
    }

    /// Datasheet ALT column, not an SDK register encoding.
    #[must_use]
    pub const fn alt(self) -> u8 {
        match self {
            Self::Spi3 | Self::Uart2 => 3,
            Self::Uart0
            | Self::Uart1
            | Self::Jtag
            | Self::I2c0
            | Self::Spi0
            | Self::Spi1
            | Self::Spi2 => 0,
            _ => 2,
        }
    }
}

/// First conflicting resource in an offline board plan.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// Physical pad already selected.
    Pad(Pad),
    /// Another pad already uses this PWM channel.
    Pwm(u8),
}

/// One simultaneous set of routes. Does not acquire hardware locks.
#[derive(Debug, Default)]
pub struct PinPlan {
    pads: u32,
    pwm: u8,
}

impl PinPlan {
    /// Reserve a single pad for board wiring such as a button or chip select.
    ///
    /// # Errors
    /// Returns the pad if already reserved.
    pub fn reserve_pad(&mut self, pad: Pad) -> Result<(), Conflict> {
        let bit = 1 << (pad as u8);
        if self.pads & bit != 0 {
            return Err(Conflict::Pad(pad));
        }
        self.pads |= bit;
        Ok(())
    }

    /// Reserve the mixed [`UART2_PC10`] route, leaving PC13 available.
    ///
    /// # Errors
    /// Neither pad is acquired if one conflicts (including SPI1 or [`Route::Uart2`]).
    #[cfg(feature = "uart2")]
    pub fn reserve_uart2_pc10(&mut self) -> Result<(), Conflict> {
        let mut next = Self { ..*self };
        for (pad, _) in UART2_PC10 {
            next.reserve_pad(pad)?;
        }
        *self = next;
        Ok(())
    }

    /// Reserve all signals together.
    ///
    /// # Errors
    /// Returns the first pad or PWM conflict without changing the plan.
    pub fn reserve(&mut self, route: Route) -> Result<(), Conflict> {
        let mut next = Self { ..*self };
        for &pad in route.pads() {
            next.reserve_pad(pad)?;
        }
        if let Some(channel) = route.pwm() {
            let bit = 1 << channel;
            if self.pwm & bit != 0 {
                return Err(Conflict::Pwm(channel));
            }
            next.pwm |= bit;
        }
        *self = next;
        Ok(())
    }
}

/// Compute an exact core-clock `SysTick` reload. Returns `None` for a
/// fractional divisor, a zero reload (no interrupt) or a 24-bit overflow.
/// The caller supplies the effective clock after all dividers.
#[must_use]
pub const fn systick_reload(core_hz: u32, tick_hz: u32) -> Option<u32> {
    if tick_hz == 0 || !core_hz.is_multiple_of(tick_hz) {
        return None;
    }
    match core_hz / tick_hz {
        cycles @ 2..=0x100_0000 => Some(cycles - 1),
        _ => None,
    }
}
