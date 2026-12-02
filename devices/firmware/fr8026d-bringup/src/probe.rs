#[cfg(any(feature = "i2c", feature = "jedec"))]
use core::sync::atomic::Ordering::Release;
use core::{
    arch::{asm, global_asm},
    panic::PanicInfo,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
#[cfg(feature = "i2c")]
use fr8026d_chip::i2c::{I2c0, I2c1};

global_asm!(include_str!("startup.s"));

const INIT: u32 = 0x4652_3236;
#[cfg(feature = "i2c")]
const BUS_REQUEST: u32 = 0x4932_4321;
#[cfg(feature = "jedec")]
const JEDEC_REQUEST: u32 = 0x4a45_4449;

// These symbols provide the debugger interface in both images.
#[unsafe(no_mangle)]
/// Debugger phase or terminal error code.
pub static fr26_phase: AtomicU32 = AtomicU32::new(INIT);
#[unsafe(no_mangle)]
/// Number of completed bare loops or scheduled task activations.
pub static fr26_heartbeat: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
/// SRAM command for explicitly arming the two prequalified bus routes.
#[cfg(feature = "i2c")]
pub static fr26_bus_request: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
/// 0 unarmed, 1 both initialized, 2 unsupported clock, 3 pin unlock failed.
#[cfg(feature = "i2c")]
pub static fr26_bus_ready: AtomicU32 = AtomicU32::new(0);

/// Writing JEDEC_REQUEST opts in to one read-only identification per reset.
#[unsafe(no_mangle)]
#[cfg(feature = "jedec")]
pub static fr26_jedec_request: AtomicU32 = AtomicU32::new(0);
/// 0 idle, 1 reading, 2 valid, 3 controller not ready, 4 timeout, 5 invalid ID.
#[unsafe(no_mangle)]
#[cfg(feature = "jedec")]
pub static fr26_jedec_status: AtomicU32 = AtomicU32::new(0);
/// Successful JEDEC reply, with the manufacturer in the least significant byte.
#[unsafe(no_mangle)]
#[cfg(feature = "jedec")]
pub static fr26_jedec_id: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "i2c")]
struct SingleCore;
#[cfg(feature = "i2c")]
critical_section::set_impl!(SingleCore);

#[cfg(feature = "i2c")]
// SAFETY: This image runs on one core. All firmware critical sections mask
// interrupts and restore PRIMASK to its previous value, including nested calls.
unsafe impl critical_section::Impl for SingleCore {
    unsafe fn acquire() -> critical_section::RawRestoreState {
        let primask: u32;
        // SAFETY: Privileged code on the sole Cortex-M33 CPU.
        unsafe { asm!("mrs {}, PRIMASK", "cpsid i", out(reg) primask, options(nostack)) }
        primask & 1 != 0
    }

    unsafe fn release(was_masked: critical_section::RawRestoreState) {
        if !was_masked {
            // SAFETY: The matching acquire observed interrupts enabled.
            unsafe { asm!("cpsie i", options(nostack)) }
        }
    }
}

/// Reset initialized RAM before entering here. Clock checks are read-only.
pub fn verify_startup() {
    if fr26_phase.load(Relaxed) != INIT || fr26_heartbeat.load(Relaxed) != 0 {
        fr26_fail(0xb001);
    }
    let (sel, div) = clock_registers();
    if !super::clock::supports_24_mhz(sel, div) {
        fr26_fail(0xb002);
    }
}

fn clock_registers() -> (u32, u32) {
    // SAFETY: FR802x system clock select and divide are readable word registers.
    unsafe {
        (
            (0xe005_3004 as *const u32).read_volatile(),
            (0xe005_3008 as *const u32).read_volatile(),
        )
    }
}

/// Holds the bus controllers for the lifetime of the single polling context.
pub struct Probe {
    #[cfg(feature = "i2c")]
    buses: Option<(I2c0, I2c1)>,
}

impl core::fmt::Debug for Probe {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut probe = f.debug_struct("Probe");
        #[cfg(feature = "i2c")]
        probe.field("buses_ready", &self.buses.is_some());
        probe.finish()
    }
}

impl Probe {
    /// # Safety
    /// Exactly one polling context may be created. The board operator must
    /// confirm the pin routing, pull-ups and exclusive use before arming buses.
    /// Before requesting JEDEC the operator must exclude DMA, XIP, debugger
    /// memory polling and other QSPI users until completion or confirmed idle.
    pub unsafe fn claim() -> Self {
        Self {
            #[cfg(feature = "i2c")]
            buses: None,
        }
    }

    /// Service the optional board commands and advance the heartbeat.
    pub fn poll(&mut self) {
        #[cfg(feature = "i2c")]
        if fr26_bus_ready.load(Relaxed) == 0 && fr26_bus_request.load(Relaxed) == BUS_REQUEST {
            let (sel, div) = clock_registers();
            if super::clock::supports_i2c_24_mhz(sel, div) {
                // SAFETY: claim's contract reserves both routes. Only the explicit
                // debugger request arms pin configuration and no transfer is issued.
                let buses = unsafe { (I2c0::new(), I2c1::new()) };
                let status = if buses.0.needs_recovery() || buses.1.needs_recovery() {
                    3
                } else {
                    1
                };
                self.buses = Some(buses);
                fr26_bus_ready.store(status, Release);
            } else {
                fr26_bus_ready.store(2, Release);
            }
        }
        #[cfg(feature = "jedec")]
        if fr26_jedec_status.load(Relaxed) == 0 && fr26_jedec_request.load(Relaxed) == JEDEC_REQUEST
        {
            use fr8026d_chip::flash::{self, Error};
            fr26_jedec_status.store(1, Relaxed);
            // SAFETY: All code, handlers, data and stacks live in SRAM. The
            // operator grants exclusive controller access by issuing the request.
            let status = match unsafe { flash::read_jedec_id() } {
                Ok([manufacturer, kind, capacity]) => {
                    fr26_jedec_id.store(
                        u32::from_le_bytes([manufacturer, kind, capacity, 0]),
                        Relaxed,
                    );
                    2
                }
                Err(Error::NotReady) => 3,
                Err(Error::Timeout) => 4,
                Err(Error::InvalidId) => 5,
            };
            fr26_jedec_status.store(status, Release);
        }
        fr26_heartbeat.fetch_add(1, Relaxed);
    }
}

#[unsafe(no_mangle)]
/// Record a terminal diagnostic and halt the polling context.
pub extern "C" fn fr26_fail(code: u32) -> ! {
    // SAFETY: Terminal failure in the privileged probe.
    unsafe { asm!("cpsid i", options(nostack)) }
    fr26_phase.store(code, Relaxed);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    fr26_fail(0xb003)
}
