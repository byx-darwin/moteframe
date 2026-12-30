//! Reference UART2. Only the simulator queues synthetic TX.
use super::{
    hw,
    serial::{Channel, Port},
};
use core::sync::atomic::AtomicU32;
use hw::uart2::Channel as Hardware;

type Endpoint = Port<Hardware, 64, 64>;

#[unsafe(no_mangle)]
pub(super) static UART2_PORT: Endpoint = Port::new();
#[unsafe(no_mangle)]
static UART2_OWNED: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART2_RX_BYTES: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART2_FIRST: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART2_RECOVERIES: AtomicU32 = AtomicU32::new(0);

impl Channel for Hardware {
    const OWNED: &'static AtomicU32 = &UART2_OWNED;
    const FIRST: &'static AtomicU32 = &UART2_FIRST;
    const RX_BYTES: &'static AtomicU32 = &UART2_RX_BYTES;
    const RECOVERIES: &'static AtomicU32 = &UART2_RECOVERIES;
    const INCOMPLETE: u32 = 1 << 7;
    const START: u32 = 49;

    #[cfg(feature = "sdk-replay")]
    fn on_enable() {
        super::replay::serial2::on_enable();
    }

    #[cfg(feature = "sdk-replay")]
    fn observe(bytes: &[u8]) {
        super::replay::serial2::observe(bytes);
    }
}

#[unsafe(no_mangle)]
extern "C" fn Uart2Irq() {
    UART2_PORT.interrupt();
}

pub(super) fn start(clock: hw::Clocks) {
    UART2_PORT.start(clock);
}
