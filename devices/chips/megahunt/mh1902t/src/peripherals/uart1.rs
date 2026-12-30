//! UART1 on PD4 (RX, ALT0) and PD5 (TX, ALT0).
//! Reserve both pads before starting. For passive reception park PD5
//! with `gpio_input(io, Port::D, 5, false)` and keep the GPIO clock enabled.
use super::{Port, uart};
pub use uart::{Error, Fault, StartError};

/// External IRQ, excluding the 16 core vectors.
pub const IRQ: u32 = 6;

/// Sealed hardware mapping for UART1.
#[derive(Debug)]
pub enum Channel {}

impl uart::sealed::Mapping for Channel {
    const NAME: &'static str = "Uart1";
    const BASE: u32 = 0x4001_7000;
    const CLOCK: u32 = 1 << 1;
    const PORT: Port = Port::D;
    const RX: u32 = 4;
    const TX: u32 = 5;
    const TX_ALT: u32 = 0;
}

impl uart::Instance for Channel {
    const IRQ: u32 = IRQ;
}

/// Owned UART1 with static byte queues. A zero TX size selects receive-only use.
pub type Uart1<const RX: usize, const TX: usize> = uart::Uart<Channel, RX, TX>;
