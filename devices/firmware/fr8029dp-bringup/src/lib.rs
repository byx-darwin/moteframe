//! FR8029DP board interfaces and reference radio runtime.
#![no_std]
#![deny(unsafe_code)]

#[cfg(all(
    target_os = "none",
    any(feature = "ble-scan", feature = "ble-peripheral-radio")
))]
#[allow(unsafe_code)]
mod ble_scan;

#[cfg(all(
    target_os = "none",
    any(feature = "ble-central-radio", feature = "ble-peripheral-radio")
))]
#[allow(unsafe_code)]
mod cycle_clock;

#[cfg(all(target_os = "none", feature = "ble-ab-ota"))]
#[allow(unsafe_code)]
mod xip_flash;

#[cfg(all(
    target_os = "none",
    any(feature = "ble-scan", feature = "ble-peripheral-radio")
))]
#[allow(unsafe_code)]
pub mod radio_runtime;

pub mod ab_layout;
#[cfg(feature = "ab-ota")]
pub mod ab_ota;
mod ab_ranges;

#[cfg(any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual"))]
pub mod board_work;

#[cfg(feature = "ble-ab-ota")]
pub mod local_maintenance;

#[cfg(feature = "spi-panel-probe")]
pub mod panel_probe;

#[cfg(any(feature = "psram", feature = "psram-display"))]
pub mod psram_probe;

#[cfg(all(
    feature = "ble-service-timing",
    any(feature = "ble-gatt-peripheral", feature = "ble-gatt-dual")
))]
pub mod echo_receipt;

#[cfg(feature = "ble-service-timing")]
pub mod service_timing;

/// Expected value in the probe's initialized SRAM.
pub const INITIAL_WORD: u32 = 0x4450_5231;
/// CPU clock used by the heartbeat probe and the FreeRTOS tick.
pub const CLOCK_HZ: u32 = 24_000_000;

/// Debugger-visible startup status shared by reference and product firmware.
#[cfg(target_os = "none")]
pub mod startup_status {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    // The on-target watermark tool locates this initialized word in the ELF.
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    static fr29dp_phase: AtomicU32 = AtomicU32::new(super::INITIAL_WORD);

    /// Runtime phase reported to the debugger.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Phase {
        /// Initialization completed and the bare-metal foreground is running.
        BareRunning,
        /// The application is about to start FreeRTOS.
        StartingScheduler,
        /// FreeRTOS entered the application's task.
        FreeRtosRunning,
        /// The runtime entered a terminal fault. Use a code of at least 0x100.
        Fault(u32),
    }

    /// Read the startup word, including its initialization sentinel before the first report.
    #[inline]
    pub fn read() -> u32 {
        fr29dp_phase.load(Relaxed)
    }

    /// Publish a runtime transition to the debugger.
    #[inline]
    pub fn record(phase: Phase) {
        let code = match phase {
            Phase::BareRunning => 1,
            Phase::StartingScheduler => 2,
            Phase::FreeRtosRunning => 3,
            Phase::Fault(code) => code,
        };
        fr29dp_phase.store(code, Relaxed);
    }
}

/// Register and RAM observations before starting either runtime.
#[derive(Clone, Copy, Debug)]
pub struct Startup {
    /// System Control Block CPU identification.
    pub cpuid: u32,
    /// FR802x system clock selection.
    pub clock_select: u32,
    /// FR802x system clock divider.
    pub clock_divide: u32,
    /// Probe word initialized from the linked image.
    pub initialized_word: u32,
    /// Probe word from the zeroed SRAM section.
    pub zeroed_word: u32,
}

/// Reason the probe could not start.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupError {
    /// The CPU does not identify itself as an Arm Cortex-M33.
    Cpu = 0x100,
    /// The CPU does not use a supported undivided 24 MHz clock.
    Clock = 0x101,
    /// Startup did not set the initialized and zeroed SRAM probe words.
    Initialization = 0x102,
}

impl Startup {
    /// Check that the CPU, linked image and time base agree with this probe.
    ///
    /// # Errors
    /// Returns the first startup condition that does not match.
    pub fn verify(self) -> Result<(), StartupError> {
        // Check implementer and part number. Variant, revision and architecture
        // are deliberately excluded from that test.
        if self.cpuid & 0xff00_fff0 != 0x4100_d210 {
            return Err(StartupError::Cpu);
        }
        if self.initialized_word != INITIAL_WORD || self.zeroed_word != 0 {
            return Err(StartupError::Initialization);
        }
        // FR802x reference manual v1.5, SOCCLKSEL and SOCCLKDIV.
        if self.clock_select & (0b111 | (1 << 6) | (1 << 11)) != 0 || self.clock_divide & 0xf != 0 {
            return Err(StartupError::Clock);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{INITIAL_WORD, Startup, StartupError};

    const EXPECTED: Startup = Startup {
        cpuid: 0x410f_d213,
        clock_select: 0,
        clock_divide: 0,
        initialized_word: INITIAL_WORD,
        zeroed_word: 0,
    };

    #[test]
    fn accepts_the_nominal_24mhz_cortex_m33_startup() {
        assert_eq!(EXPECTED.verify(), Ok(()));
        assert_eq!(
            Startup {
                cpuid: 0x411f_d212,
                clock_select: 1 << 8,
                clock_divide: 3 << 10,
                ..EXPECTED
            }
            .verify(),
            Ok(())
        );
    }

    #[test]
    fn rejects_cpu_and_data_initialization_faults() {
        assert_eq!(
            Startup {
                cpuid: 0x410f_c241,
                ..EXPECTED
            }
            .verify(),
            Err(StartupError::Cpu)
        );
        assert_eq!(
            Startup {
                initialized_word: 0,
                ..EXPECTED
            }
            .verify(),
            Err(StartupError::Initialization)
        );
        assert_eq!(
            Startup {
                zeroed_word: 1,
                ..EXPECTED
            }
            .verify(),
            Err(StartupError::Initialization)
        );
    }

    #[test]
    fn rejects_clock_mux_and_divider_changes() {
        for bit in [0, 1, 2, 6, 11] {
            assert_eq!(
                Startup {
                    clock_select: 1 << bit,
                    ..EXPECTED
                }
                .verify(),
                Err(StartupError::Clock)
            );
        }
        for bit in 0..4 {
            assert_eq!(
                Startup {
                    clock_divide: 1 << bit,
                    ..EXPECTED
                }
                .verify(),
                Err(StartupError::Clock)
            );
        }
    }
}
