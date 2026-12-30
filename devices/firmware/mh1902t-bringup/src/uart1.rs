//! Shared task/foreground and IRQ6 adapter. No protocol parsing or wire echo.
use super::{Bus, fail, hw, optional};
use core::{
    arch::asm,
    cell::UnsafeCell,
    sync::atomic::{
        AtomicBool, AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use hw::uart1::{Error, IRQ, Uart1};

#[cfg(not(feature = "uart1-rx-hex"))]
type Driver = Uart1<64, 64>;
#[cfg(feature = "uart1-rx-hex")]
type Driver = Uart1<256, 0>;
const BIT: u32 = 1 << IRQ;
struct Port(UnsafeCell<Driver>);
// SAFETY: the only access is with_port, which excludes maskable interrupts
// on this single core. An atomic claim also excludes a terminal exception
// interrupting a borrow. No reference escapes the closure.
unsafe impl Sync for Port {}
#[unsafe(no_mangle)]
static UART1_PORT: Port = Port(UnsafeCell::new(Driver::new()));
static CLAIMED: AtomicBool = AtomicBool::new(false);
#[unsafe(no_mangle)]
static UART1_OWNED: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_RX_BYTES: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_FIRST: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
pub(super) static UART1_RECOVERIES: AtomicU32 = AtomicU32::new(0);

// Only the foreground owner schedules recovery. IRQ6 never touches this tick.
static QUIET_START: AtomicU32 = AtomicU32::new(0);
const RETAINED: u32 = 1 << 14;
const INCOMPLETE: u32 = 1 << 6;

fn critical<T>(operation: impl FnOnce() -> T) -> T {
    let saved: u32;
    // SAFETY: privileged task, foreground or ISR. Preserve PRIMASK and
    // leave FreeRTOS BASEPRI unchanged. No sleeping or kernel calls inside.
    unsafe {
        asm!("mrs {}, PRIMASK","cpsid i",out(reg)saved,options(nostack));
    }
    let result = operation();
    // SAFETY: same execution context as the matching cpsid above.
    unsafe {
        asm!("msr PRIMASK, {}", "isb", in(reg)saved,options(nostack));
    }
    result
}

pub(super) fn with_port<T>(operation: impl FnOnce(&mut Driver) -> T) -> Option<T> {
    critical(|| {
        if CLAIMED.swap(true, Acquire) {
            return None;
        }
        // SAFETY: unique claim, including terminal preemption. Both profiles
        // abort on panic and no error path resumes an interrupted owner.
        let value = operation(unsafe { &mut *UART1_PORT.0.get() });
        CLAIMED.store(false, Release);
        Some(value)
    })
}

pub(super) fn disable() {
    // SAFETY: NVIC write-one-to-disable, IRQ6 only. Do not disturb TIMM0.
    unsafe {
        (0xe000_e180 as *mut u32).write_volatile(BIT);
        asm!("dsb", "isb", options(nostack));
    }
}

fn try_enable() -> bool {
    // An immediately pending line error may disable IRQ6 in the ISR.
    // Finish readback before restoring PRIMASK to distinguish that from
    // an actual NVIC failure.
    critical(|| {
        // SAFETY: the port is initialized, its owner has released the borrow
        // and IRQ6 is still disabled. Priority 12, no kernel API from the ISR.
        unsafe {
            let priority = (0xe000_e400 + IRQ) as *mut u8;
            priority.write_volatile(0xc0);
            (0xe000_e280 as *mut u32).write_volatile(BIT);
            (0xe000_e100 as *mut u32).write_volatile(BIT);
            asm!("dsb", "isb", options(nostack));
            #[cfg(feature = "sdk-replay")]
            super::replay::serial::on_enable();
            let enabled = priority.read_volatile() == 0xc0
                && (0xe000_e100 as *const u32).read_volatile() & BIT != 0;
            if !enabled {
                disable();
            }
            enabled
        }
    })
}

pub(super) fn start(clock: hw::Clocks) {
    disable();
    // PinPlan reserved both pads. Park TX before enabling the UART clock
    // and retain this input even if the receiver fails to start.
    #[cfg(feature = "uart1-rx-hex")]
    if hw::gpio_input(&mut Bus, hw::Port::D, 5, false).is_err() {
        #[cfg(feature = "uart1-rx-diag")]
        return stop_start(*b"GPIO");
        #[cfg(not(feature = "uart1-rx-diag"))]
        fail(44)
    }
    UART1_OWNED.store(1, Release);
    let started = with_port(|p| {
        #[cfg(not(feature = "uart1-rx-hex"))]
        let result = p.start(&mut Bus, clock, 115_200);
        #[cfg(all(feature = "uart1-rx-hex", not(feature = "uart1-rx-diag")))]
        let result = p.start_rx_only(&mut Bus, clock, 115_200);
        #[cfg(feature = "uart1-rx-diag")]
        let result = p.start_rx_only_detailed(&mut Bus, clock, 115_200);
        if result.is_err() && !p.isolated() {
            UART1_OWNED.store(0, Release);
        }
        result
    });
    #[cfg(not(feature = "uart1-rx-diag"))]
    {
        if started != Some(Ok(())) {
            fail(44)
        }
        if !try_enable() {
            fail(45)
        }
    }
    #[cfg(feature = "uart1-rx-diag")]
    match started {
        Some(Ok(())) => {
            if !try_enable() {
                stop_start(*b"IRQ6");
            }
        }
        Some(Err(error)) => stop_start(reason(error)),
        None => stop_start(*b"LOCK"),
    }
}

pub(super) fn note(error: Error) {
    let code = match error {
        Error::Line(bits) => 0x100 | u32::from(bits),
        Error::Overflow => 0x200,
        Error::Interrupt(id) => 0x300 | u32::from(id),
        Error::TxTimeout => 0x400,
        _ => 0x500,
    };
    let _ = UART1_FIRST.compare_exchange(0, code, Relaxed, Relaxed);
}

#[unsafe(no_mangle)]
extern "C" fn Uart1Irq() {
    match with_port(|port| port.on_interrupt(&mut Bus)) {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            disable();
            note(error);
        }
        None => fail(45),
    }
}

#[cfg(not(feature = "uart1-rx-hex"))]
pub(super) fn service() {
    if let Err(code) = drain(&mut [0; 64]) {
        fail(code)
    }
}

// None indicates a new gap. Never join the two sides of a failed stream.
fn drain(bytes: &mut [u8]) -> Result<Option<usize>, u32> {
    match with_port(|p| p.read(bytes)) {
        Some(Ok(n)) => {
            UART1_RX_BYTES.fetch_add(n as u32, Relaxed);
            #[cfg(feature = "sdk-replay")]
            super::replay::serial::observe(&bytes[..n]);
            Ok(Some(n))
        }
        Some(Err(Error::RecoveryRequired)) if UART1_RECOVERIES.load(Relaxed) == 0 => {
            // One reset per boot. Require at least one full 1 ms tick
            // without a byte, error or active receiver before rearming.
            // The 100 tick heartbeat deadline and timer guard stay active.
            disable();
            let Some(settling) = with_port(|p| p.settling()) else {
                fail(46)
            };
            if !settling {
                if with_port(|p| p.begin_recovery(&mut Bus)) != Some(Ok(())) {
                    return Err(46);
                }
                QUIET_START.store(super::ticks(), Relaxed);
                return Ok(None);
            } else if super::ticks().wrapping_sub(QUIET_START.load(Relaxed)) >= 2 {
                if with_port(|p| p.finish_recovery(&mut Bus)) != Some(Ok(())) {
                    return Err(46);
                }
                UART1_RECOVERIES.store(1, Relaxed);
                if !try_enable() {
                    #[cfg(feature = "uart1-rx-diag")]
                    {
                        shutdown();
                        return Err(45);
                    }
                    #[cfg(not(feature = "uart1-rx-diag"))]
                    fail(45)
                }
            }
            Ok(Some(0))
        }
        Some(Err(_)) => Err(47),
        None => fail(45),
    }
}

#[cfg(feature = "uart1-rx-hex")]
#[unsafe(no_mangle)]
pub(super) static UART1_MONITOR_STOP: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "uart1-rx-hex")]
const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[cfg(feature = "uart1-rx-diag")]
fn reason(error: hw::uart1::StartError) -> [u8; 4] {
    use hw::uart1::StartError as E;
    match error {
        E::Running => *b"OPEN",
        E::RecoveryRequired => *b"ISOL",
        E::Capacity => *b"SIZE",
        E::Baud => *b"BAUD",
        E::ClockInUse => *b"BUSY",
        E::TxPad => *b"PAD5",
        E::Gate => *b"GATE",
        E::Mux => *b"MUX4",
        E::NotReady => *b"RDY1",
        E::Dlab => *b"DLAB",
        E::Divisor => *b"DIVR",
        E::Bank => *b"BANK",
        E::Format => *b"LCR3",
        E::Mask => *b"MASK",
        E::Fifo => *b"FIFO",
        E::Line(bits) => [
            b'L',
            b'S',
            HEX[usize::from(bits >> 4)],
            HEX[usize::from(bits & 15)],
        ],
        E::NotIdle => *b"TEMT",
        E::Arm => *b"ARM1",
    }
}

// The four ASCII bytes distinguish a latched startup failure from the
// one-byte runtime stop codes. Never resume or service a rejected receiver.
#[cfg(feature = "uart1-rx-diag")]
pub(super) fn stop_start(reason: [u8; 4]) {
    disable();
    shutdown();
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
        if optional::CLEANUP.load(Relaxed) & INCOMPLETE != 0 {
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
        match drain(&mut bytes) {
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
                disable();
                UART1_MONITOR_STOP.store(code, Relaxed);
                self.column = 0;
                Self::print(b"\r\n!STOP\r\n");
            }
        }
    }
}

pub(super) fn interrupted() {
    if UART1_OWNED.load(Acquire) != 0 {
        optional::CLEANUP.fetch_or(RETAINED | INCOMPLETE, Relaxed);
    }
}

pub(super) fn shutdown() {
    if UART1_OWNED.load(Acquire) == 0 {
        return;
    }
    disable();
    // No sideband handshake in the generic reference. Even an idle UART
    // cannot prove the peer will remain quiet. Keep its route until reset.
    if with_port(|p| p.isolate(&mut Bus)) == Some(Ok(())) {
        optional::CLEANUP.fetch_or(RETAINED, Relaxed);
    } else {
        interrupted();
    }
}
