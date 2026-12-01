//! FR802x PWM_4 output on PA4, driven by the 24 MHz crystal clock.

use crate::gpio;
use core::ptr::{read_volatile, write_volatile};

const PORT_A: usize = 0xe005_2000;
const APB0_SELECT: usize = 0xe005_3018;
const APB0_DIVIDER: usize = 0xe005_301c;
const APB0_GATES: usize = 0xe005_3024;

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
    update(APB0_SELECT, 3 << 10, 0);
    update(APB0_DIVIDER, 15 << 20, 0);
    update(APB0_GATES, 0, 1 << 7);

    // Disable output immediately. Keep the channel's default level low and
    // configure the waveform before routing the peripheral to the pin.
    update(OUTPUT_ENABLE, CHANNEL << 16, CHANNEL);
    update(COUNTER_ENABLE, GROUP, 0);
    update(UPDATE, GROUP, 0);
    update(OUTPUT_SELECT, CHANNEL, 0);
    update(OUTPUT_CONTROL, CHANNEL | (CHANNEL << 16), 0);
    write(GROUP1_PRESCALE, 0);
    write(GROUP1_PERIOD, PERIOD_TICKS - 1);
    write(GROUP1_CHANNEL0_RISE, 0);
    write(GROUP1_CHANNEL0_FALL, PERIOD_TICKS / 2);
    update(UPDATE, 0, GROUP);
    update(CHANNEL_ENABLE, 0, CHANNEL);

    update(PORT_A + 8, 0, 1 << PA4);
    update(PORT_A + 0x1c, 15 << (PA4 * 4), 5 << (PA4 * 4));
}

/// Enable or mute the configured PWM_4 output. This performs no polling.
///
/// # Safety
/// The same foreground must have called [`initialize_pa4`] and must still own
/// the output, group 1 and its PWM clock. Hold the shared register ownership
/// for the duration of the call.
#[inline]
pub unsafe fn set_pa4(enabled: bool) {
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
