//! Reference UART1. Only the simulator queues synthetic TX.
use super::{
    hw,
    serial::{Channel, Port},
};
use core::sync::atomic::AtomicU32;
use hw::uart1::Channel as Hardware;

#[cfg(all(feature = "uart1-rx-hex", not(feature = "uart1-rx-diag")))]
use super::fail;
#[cfg(feature = "uart1-rx-diag")]
use super::optional;
#[cfg(feature = "uart1-rx-hex")]
use super::{Bus, Relaxed, serial::HEX};

#[cfg(feature = "uart1-rx-hex")]
type Endpoint = Port<Hardware, 256, 0>;
#[cfg(not(feature = "uart1-rx-hex"))]
type Endpoint = Port<Hardware, 64, 64>;

#[unsafe(no_mangle)]
pub(super) static UART1_PORT: Endpoint = Port::new();
#[unsafe(no_mangle)]
static UART1_OWNED: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_RX_BYTES: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_FIRST: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_RECOVERIES: AtomicU32 = AtomicU32::new(0);

impl Channel for Hardware {
    const OWNED: &'static AtomicU32 = &UART1_OWNED;
    const FIRST: &'static AtomicU32 = &UART1_FIRST;
    const RX_BYTES: &'static AtomicU32 = &UART1_RX_BYTES;
    const RECOVERIES: &'static AtomicU32 = &UART1_RECOVERIES;
    const INCOMPLETE: u32 = 1 << 6;
    const START: u32 = 44;

    #[cfg(feature = "sdk-replay")]
    fn on_enable() {
        super::replay::serial::on_enable();
    }

    #[cfg(feature = "sdk-replay")]
    fn observe(bytes: &[u8]) {
        super::replay::serial::observe(bytes);
    }
}

#[unsafe(no_mangle)]
extern "C" fn Uart1Irq() {
    UART1_PORT.interrupt();
}

#[cfg(not(feature = "uart1-rx-hex"))]
pub(super) fn start(clock: hw::Clocks) {
    UART1_PORT.start(clock);
}

#[cfg(feature = "uart1-rx-hex")]
pub(super) fn start(clock: hw::Clocks) {
    UART1_PORT.disable();
    // PinPlan reserved both pads. Park TX before enabling the UART clock
    // and retain this input even if the receiver fails to start.
    if hw::gpio_input(&mut Bus, hw::Port::D, 5, false).is_err() {
        #[cfg(feature = "uart1-rx-diag")]
        return stop_start(*b"GPIO");
        #[cfg(not(feature = "uart1-rx-diag"))]
        fail(44)
    }
    #[cfg(not(feature = "uart1-rx-diag"))]
    let started = UART1_PORT.open(|p| p.start_rx_only(&mut Bus, clock, 115_200));
    #[cfg(feature = "uart1-rx-diag")]
    let started = UART1_PORT.open(|p| p.start_rx_only_detailed(&mut Bus, clock, 115_200));
    #[cfg(not(feature = "uart1-rx-diag"))]
    {
        if started != Some(Ok(())) {
            fail(44)
        }
        if !UART1_PORT.try_enable() {
            fail(45)
        }
    }
    #[cfg(feature = "uart1-rx-diag")]
    match started {
        Some(Ok(())) => {
            if !UART1_PORT.try_enable() {
                stop_start(*b"IRQ6");
            }
        }
        Some(Err(error)) => stop_start(super::serial::reason(error)),
        None => stop_start(*b"LOCK"),
    }
}

#[cfg(feature = "uart1-rx-hex")]
#[unsafe(no_mangle)]
pub(super) static UART1_MONITOR_STOP: AtomicU32 = AtomicU32::new(0);

// The four ASCII bytes distinguish a latched startup failure from the
// one-byte runtime stop codes. Never resume or service a rejected receiver.
#[cfg(feature = "uart1-rx-diag")]
pub(super) fn stop_start(reason: [u8; 4]) {
    UART1_PORT.disable();
    UART1_PORT.shutdown();
    UART1_MONITOR_STOP.store(u32::from_le_bytes(reason), Relaxed);
}

#[cfg(feature = "uart1-rx-diag")]
pub(super) fn report() {
    let stop = UART1_MONITOR_STOP.load(Relaxed);
    if stop == 0 {
        RxHex::print(b"OK");
    } else {
        super::transmit(b'!');
        RxHex::print(&stop.to_le_bytes());
        if optional::CLEANUP.load(Relaxed) & Hardware::INCOMPLETE != 0 {
            super::transmit(b'*');
        }
    }
    RxHex::print(b"\r\n");
}

/// Opt-in bench console. Only the foreground writes UART0, with IRQ6
/// unmasked and no driver borrow. A text row is not a protocol frame.
#[cfg(feature = "uart1-rx-hex")]
#[derive(Default)]
pub(super) struct RxHex {
    column: u8,
}

#[cfg(feature = "uart1-rx-hex")]
impl RxHex {
    pub(super) fn print(text: &[u8]) {
        for &byte in text {
            super::transmit(byte);
        }
    }

    pub(super) fn finish(&mut self) {
        if self.column != 0 {
            Self::print(b"\r\n");
            self.column = 0;
        }
    }

    pub(super) fn service(&mut self) {
        if UART1_MONITOR_STOP.load(Relaxed) != 0 {
            return;
        }
        // At most 10 UART0 characters per wake (0.87 ms of wire time).
        // Leave the backlog in the RX ring, where overflow is observable.
        let mut bytes = [0; 2];
        match UART1_PORT.drain(&mut bytes) {
            Ok(Some(0)) => self.finish(),
            Ok(Some(n)) => {
                for &byte in &bytes[..n] {
                    if self.column == 0 || self.column == 16 {
                        Self::print(b"\r\nRX");
                        self.column = 0;
                    }
                    Self::print(&[
                        b' ',
                        HEX[usize::from(byte >> 4)],
                        HEX[usize::from(byte & 15)],
                    ]);
                    self.column += 1;
                }
            }
            Ok(None) => {
                self.column = 0;
                Self::print(b"\r\n!GAP\r\n");
            }
            Err(code) => {
                // No further rearm. Keep the faulted route exclusively held
                // and the separate heartbeat alive for the operator.
                UART1_PORT.disable();
                UART1_MONITOR_STOP.store(code, Relaxed);
                self.column = 0;
                Self::print(b"\r\n!STOP\r\n");
            }
        }
    }
}
