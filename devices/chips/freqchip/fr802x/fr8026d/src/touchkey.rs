//! TouchKey continuous scans on the FR8026D QFN32 analog pads.
//!
//! Reserve the PP3/CMOD pad and its external capacitor for the controller.
//! PC2 and PC3 share pads with the PMU pins PP4 and PP5, respectively.

use crate::gpio::Pin;

pub use fr802x_common::touchkey::{SCAN_INTERVAL_US, Scan};

/// A bonded capacitive electrode. The controller selects its analog channel
/// after its digital pad has been switched to a floating GPIO input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Electrode {
    /// PC0, analog channel TK2.
    Pc0 = 2,
    /// PC1, analog channel TK3.
    Pc1 = 3,
    /// PC2, analog channel TK4.
    Pc2 = 4,
    /// PC3, analog channel TK5.
    Pc3 = 5,
    /// PC10, analog channel TK12.
    Pc10 = 12,
    /// PC11, analog channel TK13.
    Pc11 = 13,
    /// PC12, analog channel TK14.
    Pc12 = 14,
    /// PC13, analog channel TK15.
    Pc13 = 15,
}

impl Electrode {
    /// Return the physical digital pad that must be reserved for this electrode.
    pub const fn pin(self) -> Pin {
        match self {
            Self::Pc0 => Pin::Pc0,
            Self::Pc1 => Pin::Pc1,
            Self::Pc2 => Pin::Pc2,
            Self::Pc3 => Pin::Pc3,
            Self::Pc10 => Pin::Pc10,
            Self::Pc11 => Pin::Pc11,
            Self::Pc12 => Pin::Pc12,
            Self::Pc13 => Pin::Pc13,
        }
    }
}

/// Configuration or initialization failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// A scan must contain between one and eight channels.
    ChannelCount,
    /// One physical electrode was assigned to multiple scan slots.
    DuplicateElectrode,
    /// The GPIO block did not release an electrode's output lock.
    OutputLocked,
    /// The PMU serial transaction timed out during analog configuration.
    PmuTimeout,
}

/// Validated scan order of one to eight distinct QFN32 electrodes.
#[derive(Debug, Eq, PartialEq)]
pub struct ScanConfig<const N: usize> {
    electrodes: [Electrode; N],
    channel_map: u32,
}

impl<const N: usize> ScanConfig<N> {
    /// Validate and pack a scan order before accessing any peripheral.
    pub fn new(electrodes: [Electrode; N]) -> Result<Self, Error> {
        if !(1..=8).contains(&N) {
            return Err(Error::ChannelCount);
        }
        let mut used = 0u16;
        let mut channel_map = 0;
        for (slot, electrode) in electrodes.iter().enumerate() {
            let channel = *electrode as u32;
            let bit = 1u16 << channel;
            if used & bit != 0 {
                return Err(Error::DuplicateElectrode);
            }
            used |= bit;
            channel_map |= channel << (slot * 4);
        }
        Ok(Self {
            electrodes,
            channel_map,
        })
    }

    /// Power up and start scanning. Pins already isolated before an error
    /// remain floating. A PMU timeout can leave analog setup partly applied.
    ///
    /// # Safety
    /// Use on FR8026D with a 24 MHz reference. Exclusively own the TouchKey
    /// controller, its IRQ, the PMU analog settings, PP3/CMOD, and every
    /// selected physical pad. Release PMU aliases and any previous peripheral
    /// output (including the download UART) before starting the scan.
    /// Serialize shared clock, GPIO and pad updates. Maintain this ownership
    /// and the clocks for all subsequent samples; dropping the handle leaves
    /// scanning enabled.
    #[cfg(target_arch = "arm")]
    pub unsafe fn start(self) -> Result<Scanner<N>, Error> {
        for electrode in self.electrodes {
            // SAFETY: This caller reserved the pad and its aliases.
            unsafe { crate::gpio::float_analog(electrode.pin()) }
                .map_err(|_| Error::OutputLocked)?;
        }
        // SAFETY: Validation guarantees 1..=8 ordered channels, and the caller
        // provided exclusive ownership of the powered pads, controller and PMU.
        if unsafe { fr802x_common::touchkey::start_mapped(self.channel_map, N as u8) } {
            Ok(Scanner { _private: () })
        } else {
            Err(Error::PmuTimeout)
        }
    }
}

/// A continuous scan of exactly N channels. Samples follow the configured order.
#[cfg(target_arch = "arm")]
#[derive(Debug)]
pub struct Scanner<const N: usize> {
    _private: (),
}

#[cfg(target_arch = "arm")]
impl<const N: usize> Scanner<N> {
    /// Return the current scan, acknowledging faults and completed results.
    pub fn sample(&mut self) -> Scan<N> {
        // SAFETY: Only start constructs the handle, enforces the channel count
        // and requires exclusive ownership throughout sampling.
        unsafe { fr802x_common::touchkey::poll_mapped() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Electrode::*;

    #[test]
    fn programs_the_eight_bonded_channels_in_the_requested_order() {
        let config = ScanConfig::new([Pc13, Pc0, Pc12, Pc1, Pc11, Pc2, Pc10, Pc3]).unwrap();
        assert_eq!(config.channel_map, 0x5c4d_3e2f);
        assert_eq!(Pc0.pin(), Pin::Pc0);
        assert_eq!(Pc13.pin(), Pin::Pc13);
    }

    #[test]
    fn rejects_duplicate_and_invalid_channel_counts_before_mmio() {
        assert_eq!(
            ScanConfig::new([Pc11, Pc11]).unwrap_err(),
            Error::DuplicateElectrode
        );
        assert_eq!(ScanConfig::new([]).unwrap_err(), Error::ChannelCount);
        assert_eq!(ScanConfig::new([Pc13; 9]).unwrap_err(), Error::ChannelCount);
    }
}
