//! UART2 on PC10 (RX, ALT0) and PC15 (TX, ALT3).
//! Reserve both pads before starting. For passive reception park PC15
//! with `gpio_input(io, Port::C, 15, false)` and keep the GPIO clock enabled.
use super::{Port, uart};
pub use uart::{Error, Fault, StartError};

/// External IRQ, excluding the 16 core vectors.
pub const IRQ: u32 = 29;

/// Sealed hardware mapping for UART2.
#[derive(Debug)]
pub enum Channel {}

impl uart::sealed::Mapping for Channel {
    const NAME: &'static str = "Uart2";
    const BASE: u32 = 0x4001_5000;
    const CLOCK: u32 = 1 << 2;
    const PORT: Port = Port::C;
    const RX: u32 = 10;
    const TX: u32 = 15;
    const TX_ALT: u32 = 3;
}

impl uart::Instance for Channel {
    const IRQ: u32 = IRQ;
}

/// Owned UART2 with static byte queues. A zero TX size selects receive-only use.
pub type Uart2<const RX: usize, const TX: usize> = uart::Uart<Channel, RX, TX>;
