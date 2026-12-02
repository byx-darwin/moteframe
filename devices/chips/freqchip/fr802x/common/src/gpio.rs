//! FR802x GPIO setup for a push-pull output and capacitive input pins.

use core::ptr::{read_volatile, write_volatile};

const GPIO_A: usize = 0x5001_0000;
const PORT_A: usize = 0xe005_2000;
const APB0_GATES: usize = 0xe005_3024;

fn write(address: usize, value: u32) {
    // SAFETY: Each caller supplies an aligned FR802x GPIO or system register.
    unsafe { write_volatile(address as *mut u32, value) };
}

fn update(address: usize, clear: u32, set: u32) {
    // SAFETY: Each caller supplies an aligned, readable system register.
    let value = unsafe { read_volatile(address as *const u32) };
    write(address, (value & !clear) | set);
}

/// Configure a port A GPIO as a push-pull output with its initial latch set.
///
/// # Safety
///
/// The caller must own GPIOA pin 0 through 15, its pad and relevant clock bits.
/// Driving the chosen pin to the supplied voltage must be safe for the board.
pub unsafe fn configure_output(pin: u8, high: bool) {
    let bit = 1 << pin;
    let mux = PORT_A + 0x1c + usize::from(pin / 8) * 4;
    update(APB0_GATES, 0, 1 << 1);
    update(GPIO_A, 0, bit);
    // SAFETY: The calling board has reserved this pin.
    unsafe { set_output(pin, high) };
    update(PORT_A + 8, bit, 0);
    update(PORT_A + 0x28, bit, 0);
    update(PORT_A + 0x2c, bit, 0);
    update(mux, 15 << ((pin % 8) * 4), 0);
    update(GPIO_A, bit, 0);
}

/// Drive the latch of an initialized port A output.
///
/// # Safety
///
/// The caller must own this configured output and supply a pin in 0..16.
#[inline]
pub unsafe fn set_output(pin: u8, high: bool) {
    write(GPIO_A + if high { 0x10 } else { 0x14 }, 1 << pin);
}

#[cfg(feature = "touchkey")]
pub(crate) fn isolate_capacitive_inputs(port_b: u32, port_c: u32) {
    const GPIO_B: usize = 0x5011_0000;
    const GPIO_C: usize = 0x5021_0000;
    const PORT_B: usize = PORT_A + 0x30;
    const PORT_C: usize = PORT_A + 2 * 0x30;
    const APB1_GATES: usize = 0xe005_3030;
    const APB2_GATES: usize = 0xe005_303c;

    if port_b != 0 {
        isolate_port(GPIO_B, PORT_B, APB1_GATES, port_b);
    }
    if port_c != 0 {
        isolate_port(GPIO_C, PORT_C, APB2_GATES, port_c);
    }
}

#[cfg(feature = "touchkey")]
fn isolate_port(gpio: usize, pads: usize, gate: usize, mask: u32) {
    update(gate, 0, 1 << 2);
    update(gpio, 0, mask);
    update(pads + 8, mask, 0);
    update(pads + 0x28, mask, 0);
}
