//! FR802x PWM4 waveform registers and the existing PA4 fixed waveform.

use super::{ActiveLevel, BacklightConfig, Drive};
use crate::gpio;
use core::ptr::{read_volatile, write_volatile};

const PORT_A: usize = 0xe005_2000;
const SOC_GATE: usize = 0xe005_300c;
const APB0: u32 = 1 << 6;
const APB0_SELECT: usize = 0xe005_3018;
const CLOCK_SOURCE: u32 = 3 << 10;
const APB0_DIVIDER: usize = 0xe005_301c;
const CLOCK_DIVIDER: u32 = 15 << 20;
const APB0_GATES: usize = 0xe005_3024;
const PWM_CLOCK: u32 = 1 << 7;

const PWM: usize = 0x5006_0000;
const OUTPUT_ENABLE: usize = PWM + 0x04;
const CHANNEL_ENABLE: usize = PWM + 0x08;
const GROUP1_CHANNEL0_RISE: usize = PWM + 0x30;
const GROUP1_CHANNEL0_FALL: usize = PWM + 0x34;
const OUTPUT_SELECT: usize = PWM + 0x90;
const UPDATE: usize = PWM + 0xe4;
const OUTPUT_CONTROL: usize = PWM + 0xf8;
const COUNTER_ENABLE: usize = PWM + 0xfc;
const GROUP1_PRESCALE: usize = PWM + 0x108;
const GROUP1_PERIOD: usize = PWM + 0x10c;

const PA4: u8 = 4;
const CHANNEL: u32 = 1 << 4;
const CHANNEL_DEFAULT: u32 = CHANNEL << 16;
const GROUP: u32 = 1 << 1;
const PERIOD_TICKS: u32 = 24_000_000 / 2_000;

fn read(address: usize) -> u32 {
    // SAFETY: All callers provide aligned FR802x clock, pad or PWM registers.
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    // SAFETY: All callers provide aligned writable FR802x clock, pad or PWM registers.
    unsafe { write_volatile(address as *mut u32, value) };
}

fn update(address: usize, clear: u32, set: u32) {
    write(address, (read(address) & !clear) | set);
}

/// Configure PA4 for a muted, active-high 2 kHz output on PWM group 1 channel 0.
///
/// # Safety
/// Use on the matching FR802x register map with a 24 MHz crystal.
/// This foreground must own PA4, PWM group 1 and the PWM clock source and
/// divider. Serialize access to the clock, pads and other shared registers.
pub unsafe fn initialize_pa4() {
    // SAFETY: The configured board reserves PA4, whose inactive level is low.
    unsafe { gpio::configure_output(PA4, false) };
    configure_channel4();

    update(PORT_A + 8, 0, 1 << PA4);
    update(PORT_A + 0x1c, 15 << (PA4 * 4), 5 << (PA4 * 4));
}

/// Configure a muted active-high 2 kHz PWM_4 waveform without touching a pad.
///
/// # Safety
/// Own PWM group 1, the PWM_4 output, the shared clock source and divider.
/// The board must supply a 24 MHz crystal, serialize shared register changes
/// and keep its output pad inactive until initialization is complete.
pub unsafe fn initialize_channel4() {
    update(SOC_GATE, 0, APB0);
    configure_channel4();
}

#[inline]
fn configure_channel4() {
    select_24mhz();
    initialize_waveform(0, PERIOD_TICKS - 1, PERIOD_TICKS / 2, false);
}

fn select_24mhz() {
    update(APB0_SELECT, CLOCK_SOURCE, 0);
    update(APB0_DIVIDER, CLOCK_DIVIDER, 0);
    update(APB0_GATES, 0, PWM_CLOCK);
}

fn initialize_waveform(prescale: u32, period: u32, falling_edge: u32, idle_high: bool) {
    update(OUTPUT_ENABLE, CHANNEL_DEFAULT, CHANNEL);
    update(COUNTER_ENABLE, GROUP, 0);
    update(UPDATE, GROUP, 0);
    update(OUTPUT_SELECT, CHANNEL, 0);
    set_default(idle_high);
    write(GROUP1_PRESCALE, prescale);
    write(GROUP1_PERIOD, period);
    write(GROUP1_CHANNEL0_RISE, 0);
    write(GROUP1_CHANNEL0_FALL, falling_edge);
    update(UPDATE, 0, GROUP);
    update(CHANNEL_ENABLE, 0, CHANNEL);
}

fn set_default(high: bool) {
    update(
        OUTPUT_CONTROL,
        CHANNEL | CHANNEL_DEFAULT,
        if high { CHANNEL_DEFAULT } else { 0 },
    );
}

/// Backlight register access or configuration failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BacklightError {
    /// The PWM clock is unavailable or has a different source or divider.
    Clock,
    /// The backlight channel configuration did not read back.
    Configuration,
}

/// Configured PWM4 output. The board retains ownership of its pad and clocks.
#[derive(Debug)]
pub struct Backlight(BacklightConfig);

impl Backlight {
    /// Configure PWM4 with the panel's inactive level before selecting its mux.
    ///
    /// # Safety
    /// Own PWM4, group 1 and the 24 MHz clock settings. Keep the output pad
    /// inactive until setup returns and serialize shared register access.
    ///
    /// # Errors
    /// Reports mismatching clock settings or PWM configuration.
    pub unsafe fn claim(config: BacklightConfig) -> Result<Self, BacklightError> {
        update(SOC_GATE, 0, APB0);
        select_24mhz();
        verify_clock()?;
        let output = Self(config);
        let off_high = output.inactive_high();
        let edge = config.period.div_ceil(2);
        initialize_waveform(config.prescale, config.period, edge, off_high);
        output.verify(false, off_high, Some(edge))?;
        Ok(output)
    }

    /// Apply an 8-bit brightness. The endpoints use a steady level and stop
    /// the counter. Interior levels use the group's synchronized edge update.
    /// Check the timing and channel before enabling the light. Level zero
    /// still attempts to force the inactive level when the clock is valid.
    ///
    /// # Safety
    /// Retain the exclusive hardware claim and serialize shared register
    /// access. After a clock loss, reinitialize with the pad held inactive.
    ///
    /// # Errors
    /// Fails on a lost clock or mismatching channel readback.
    pub unsafe fn set_level(&mut self, level: u8) -> Result<(), BacklightError> {
        verify_clock()?;
        if level != 0 && !self.waveform_matches() {
            return Err(BacklightError::Configuration);
        }
        match self.0.drive(level) {
            Drive::Static(high) => {
                set_default(high);
                update(OUTPUT_ENABLE, CHANNEL_DEFAULT, CHANNEL);
                update(COUNTER_ENABLE, GROUP, 0);
                self.verify(false, high, None)
            }
            Drive::FallingEdge(edge) => {
                let off_high = self.inactive_high();
                set_default(off_high);
                update(UPDATE, GROUP, 0);
                write(GROUP1_CHANNEL0_FALL, edge);
                update(UPDATE, 0, GROUP);
                if read(UPDATE) & GROUP == 0 || read(GROUP1_CHANNEL0_FALL) != edge {
                    return Err(BacklightError::Configuration);
                }
                update(COUNTER_ENABLE, 0, GROUP);
                update(OUTPUT_ENABLE, CHANNEL | CHANNEL_DEFAULT, 0);
                self.verify(true, off_high, Some(edge))
            }
        }
    }

    const fn inactive_high(&self) -> bool {
        matches!(self.0.active, ActiveLevel::Low)
    }

    fn waveform_matches(&self) -> bool {
        read(OUTPUT_SELECT) & CHANNEL == 0
            && read(CHANNEL_ENABLE) & CHANNEL != 0
            && read(UPDATE) & GROUP != 0
            && read(GROUP1_PRESCALE) == self.0.prescale
            && read(GROUP1_PERIOD) == self.0.period
            && read(GROUP1_CHANNEL0_RISE) == 0
    }

    fn verify(&self, pulsing: bool, high: bool, edge: Option<u32>) -> Result<(), BacklightError> {
        let output = if pulsing { 0 } else { CHANNEL };
        let counter = if pulsing { GROUP } else { 0 };
        let default = if high { CHANNEL_DEFAULT } else { 0 };
        if read(OUTPUT_ENABLE) & (CHANNEL | CHANNEL_DEFAULT) == output
            && read(OUTPUT_CONTROL) & (CHANNEL | CHANNEL_DEFAULT) == default
            && read(COUNTER_ENABLE) & GROUP == counter
            && self.waveform_matches()
            && edge.is_none_or(|edge| read(GROUP1_CHANNEL0_FALL) == edge)
        {
            Ok(())
        } else {
            Err(BacklightError::Configuration)
        }
    }
}

fn verify_clock() -> Result<(), BacklightError> {
    if read(SOC_GATE) & APB0 != 0
        && read(APB0_GATES) & PWM_CLOCK != 0
        && read(APB0_SELECT) & CLOCK_SOURCE == 0
        && read(APB0_DIVIDER) & CLOCK_DIVIDER == 0
    {
        Ok(())
    } else {
        Err(BacklightError::Clock)
    }
}

/// Enable or mute the configured PWM_4 output. This performs no polling.
///
/// # Safety
/// The same foreground must have called [`initialize_pa4`] and must still own
/// the output, group 1 and its PWM clock. Hold the shared register ownership
/// for the duration of the call.
#[inline]
pub unsafe fn set_pa4(enabled: bool) {
    // SAFETY: The board owns the initialized waveform and its output pad.
    unsafe { set_channel4(enabled) };
}

/// Enable or mute the initialized PWM_4 waveform.
///
/// # Safety
/// Own the configured PWM_4 channel and group, keep its clock enabled and
/// serialize changes to shared PWM registers.
#[inline]
pub unsafe fn set_channel4(enabled: bool) {
    let output = read(OUTPUT_ENABLE);
    if (output & CHANNEL == 0) == enabled {
        return;
    }
    if enabled {
        update(COUNTER_ENABLE, 0, GROUP);
        write(OUTPUT_ENABLE, output & !CHANNEL);
    } else {
        write(OUTPUT_ENABLE, output | CHANNEL);
        update(COUNTER_ENABLE, GROUP, 0);
    }
}
