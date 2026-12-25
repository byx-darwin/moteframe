#[cfg(any(feature = "i2c", feature = "jedec", feature = "battery"))]
use core::sync::atomic::Ordering::Release;
use core::{
    arch::asm,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
#[cfg(feature = "i2c")]
use fr8026d_chip::i2c::{I2c0, I2c1};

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

/// Write ASCII VBAT as a little-endian word to take one sample when the ADC is idle.
#[cfg(feature = "battery")]
#[unsafe(no_mangle)]
pub static fr26_battery_request: AtomicU32 = AtomicU32::new(0);
/// 0 idle, 1 in progress, 2 valid raw code, 3 busy, 4 timeout, 5 power uncertain.
#[cfg(feature = "battery")]
#[unsafe(no_mangle)]
pub static fr26_battery_status: AtomicU32 = AtomicU32::new(0);
/// Last valid VBAT/4 code. Use the measured board IOLDO to convert to mV.
#[cfg(feature = "battery")]
#[unsafe(no_mangle)]
pub static fr26_battery_raw: AtomicU32 = AtomicU32::new(0);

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

/// Reset initialized RAM before entering here. Clock checks are read-only.
pub fn verify_startup() {
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.start();
    if fr26_phase.load(Relaxed) != INIT || fr26_heartbeat.load(Relaxed) != 0 {
        fr26_fail(0xb001);
    }
    #[cfg(feature = "resources")]
    {
        use moteframe_services::resources::Map;
        const SYSTICK: u32 = 1;
        const I2C_PAIR: u32 = 2;
        const QSPI: u32 = 4;
        const ANALOG: u32 = 8;
        const REQUIRED: u32 = SYSTICK | I2C_PAIR | QSPI | ANALOG;
        let request = SYSTICK
            | (u32::from(cfg!(feature = "i2c")) * I2C_PAIR)
            | (u32::from(cfg!(feature = "jedec")) * QSPI)
            | (u32::from(cfg!(feature = "battery")) * ANALOG);
        static BOARD: Map = Map::new(0, REQUIRED);
        // The startup owner retains this entire route until reset.
        if BOARD.claim(0, request).is_err() {
            fr26_fail(0xb004);
        }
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
    /// The battery request grants exclusive ownership of the idle ADC, PMU and
    /// ASP analog path on a board using the 24 MHz reference.
    /// Before requesting JEDEC the operator must exclude DMA, XIP, debugger
    /// memory polling and other QSPI users until completion or confirmed idle.
    pub unsafe fn claim() -> Self {
        #[cfg(any(feature = "logging", feature = "diagnostics"))]
        moteframe_services::BOOT.ready();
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
        #[cfg(feature = "battery")]
        if fr26_battery_status.load(Relaxed) == 0
            && fr26_battery_request.load(Relaxed) == u32::from_le_bytes(*b"VBAT")
        {
            use fr8026d_chip::battery::{self, Error};
            fr26_battery_status.store(1, Relaxed);
            // SAFETY: The debugger grants claim's ADC/analog ownership contract.
            let status = match unsafe { battery::read_raw() } {
                Ok(raw) => {
                    fr26_battery_raw.store(u32::from(raw), Relaxed);
                    2
                }
                Err(Error::Busy) => 3,
                Err(Error::Timeout) => 4,
                Err(Error::Restore) => 5,
            };
            fr26_battery_status.store(status, Release);
        }
        fr26_heartbeat.fetch_add(1, Relaxed);
    }
}

#[unsafe(no_mangle)]
/// Record a terminal diagnostic and halt the polling context.
pub extern "C" fn fr26_fail(code: u32) -> ! {
    // SAFETY: Terminal failure in the privileged probe.
    unsafe { asm!("cpsid i", options(nostack)) }
    #[cfg(any(feature = "logging", feature = "diagnostics"))]
    moteframe_services::BOOT.fail(code);
    fr26_phase.store(code, Relaxed);
    loop {
        core::hint::spin_loop();
    }
}
