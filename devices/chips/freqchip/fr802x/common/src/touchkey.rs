//! FR802x APB TouchKey controller with continuous key or panel scans.

/// Supported TouchKey input mappings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Electrode {
    /// PB14, hardware mapping index 0.
    Pb14 = 0,
    /// PB15, hardware mapping index 1.
    Pb15 = 1,
    /// PC0, hardware mapping index 2.
    Pc0 = 2,
    /// PC2, hardware mapping index 4.
    Pc2 = 4,
    /// PC3, hardware mapping index 5.
    Pc3 = 5,
    /// PC7, hardware mapping index 9.
    Pc7 = 9,
    /// PC8, hardware mapping index 10.
    Pc8 = 10,
    /// PC9, hardware mapping index 11.
    Pc9 = 11,
}

/// Scan start interval with the 1 MHz TouchKey clock.
pub const SCAN_INTERVAL_US: u32 = 5_000;

/// Result of polling the TouchKey controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scan<const CHANNELS: usize = 2> {
    /// No new sample or fault.
    Pending,
    /// A complete scan, in channel order.
    Complete([u16; CHANNELS]),
    /// A scan was aborted by the controller.
    Fault,
}

#[cfg(any(target_arch = "arm", test))]
fn channel_configuration(electrodes: &[Electrode]) -> (u32, u32, u32) {
    let mut channel_map = 0;
    let mut port_b = 0;
    let mut port_c = 0;
    for (channel, electrode) in electrodes.iter().copied().enumerate() {
        let mapping = electrode as u32;
        channel_map |= mapping << (channel * 4);
        match electrode {
            Electrode::Pb14 => port_b |= 1 << 14,
            Electrode::Pb15 => port_b |= 1 << 15,
            _ => port_c |= 1 << (mapping - 2),
        }
    }
    (channel_map, port_b, port_c)
}

#[cfg(target_arch = "arm")]
mod hardware {
    use super::{Electrode, SCAN_INTERVAL_US, Scan, channel_configuration};
    use crate::{gpio, pmu};
    use core::ptr::{read_volatile, write_volatile};

    const TOUCH: usize = 0x5009_0000;
    const EPB_GATES: usize = 0xe005_3014;
    const APB_SELECT: usize = 0xe005_3018;
    const APB_DIVIDER: usize = 0xe005_3020;
    const APB_GATES: usize = 0xe005_3024;
    const SCAN_DONE: u32 = 4;
    const SCAN_ERROR: u32 = 3;
    const LOOP_MODE: u32 = 2;

    fn read(address: usize) -> u32 {
        // SAFETY: The caller supplies an aligned FR802x system or TouchKey register.
        unsafe { read_volatile(address as *const u32) }
    }

    fn write(address: usize, value: u32) {
        // SAFETY: The caller supplies an aligned writable FR802x register.
        unsafe { write_volatile(address as *mut u32, value) };
    }

    fn update(address: usize, clear: u32, set: u32) {
        write(address, (read(address) & !clear) | set);
    }

    fn power_on() -> Option<()> {
        // SAFETY: Initialization enabled the PMU clock and owns analog settings.
        // The shared transaction serializes the PMU port.
        unsafe {
            let analog0 = pmu::exchange(0xee, None)?;
            let analog1 = pmu::exchange(0xef, None)?;
            let controller = pmu::exchange(0xa0, None)?;
            pmu::exchange(0xee, Some((analog0 & !(3 << 4)) | (1 << 2)))?;
            pmu::exchange(0xef, Some(analog1 | 0x19))?;
            pmu::exchange(0xea, Some(0x6f))?;
            pmu::exchange(0xeb, Some(0x68))?;
            pmu::exchange(0xa0, Some(controller | 2))?;
        }
        Some(())
    }

    /// Power up and start scanning the two electrodes in order.
    ///
    /// # Safety
    ///
    /// Use on the matching FR802x register map with a 24 MHz reference.
    /// The caller owns the TouchKey controller, both pads, their clock
    /// gates and the PMU analog setup during initialization.
    pub unsafe fn initialize(electrodes: [Electrode; 2]) -> bool {
        initialize_channels(electrodes, 1)
    }

    /// Power up and start scanning eight electrodes in order.
    ///
    /// # Safety
    /// Use on the matching FR802x register map with a 24 MHz reference.
    /// The caller owns the TouchKey controller, all eight pads, their clock
    /// gates and the PMU analog setup during initialization.
    pub unsafe fn initialize_panel(electrodes: [Electrode; 8]) -> bool {
        initialize_channels(electrodes, 7)
    }

    fn initialize_channels<const N: usize>(
        electrodes: [Electrode; N],
        count_register: u32,
    ) -> bool {
        let (channel_map, port_b, port_c) = channel_configuration(&electrodes);
        gpio::isolate_capacitive_inputs(port_b, port_c);
        start_scan(channel_map, count_register)
    }

    /// Start a scan using a packed register map after the chip adapter has
    /// isolated the selected physical pads.
    ///
    /// # Safety
    /// Own the TouchKey controller, its clocks, PMU analog settings, CMOD,
    /// and the selected floating pads. A 24 MHz reference is required.
    /// Supply 1..=8 channels in the low nibbles of the map and serialize
    /// shared register access. The array length used to poll must match.
    pub unsafe fn start_mapped(channel_map: u32, count: u8) -> bool {
        if !(1..=8).contains(&count) {
            return false;
        }
        // The touch clock is on APB0, independent of the electrodes' GPIO bank.
        update(0xe005_300c, 0, 1 << 6);
        start_scan(channel_map, u32::from(count - 1))
    }

    fn start_scan(channel_map: u32, count_register: u32) -> bool {
        update(EPB_GATES, 0, 1 << 3);
        update(APB_SELECT, 3 << 14, 0);
        update(APB_DIVIDER, 0xfff << 12, 23 << 12);
        update(APB_GATES, 0, 1 << 9);
        if power_on().is_none() {
            return false;
        }

        write(TOUCH, 0);
        write(TOUCH + 0x04, LOOP_MODE);
        write(TOUCH + 0x08, SCAN_INTERVAL_US);
        write(TOUCH + 0x10, count_register); // channel count minus one
        write(TOUCH + 0x14, 0); // one measurement per channel
        write(TOUCH + 0x1c, channel_map);
        write(TOUCH + 0x24, 2);
        // Deliver out-of-range values to the per-key filter without aborting
        // the whole scan before the other key can be measured.
        write(TOUCH + 0x30, 0xffff);
        write(TOUCH + 0x34, 0); // foreground polls the raw status
        write(TOUCH + 0x38, 7);
        write(TOUCH, 1);
        write(TOUCH + 0x04, LOOP_MODE | 1);
        true
    }

    /// Read a completed scan or acknowledge a fault and restart scanning.
    ///
    /// # Safety
    ///
    /// Call only from the same foreground that initialized the controller.
    #[inline]
    pub unsafe fn sample() -> Scan {
        sample_channels()
    }

    /// Read an eight-channel scan or acknowledge a fault and restart scanning.
    ///
    /// # Safety
    /// Call only from the same foreground that initialized the panel.
    #[inline]
    pub unsafe fn sample_panel() -> Scan<8> {
        sample_channels()
    }

    /// Poll an initialized mapped scan without touching unrelated channels.
    ///
    /// # Safety
    /// Only the owning caller may poll. N must equal the configured count
    /// (1..=8) and the peripheral clocks must remain enabled.
    #[inline]
    pub unsafe fn poll_mapped<const N: usize>() -> Scan<N> {
        sample_channels()
    }

    fn sample_channels<const N: usize>() -> Scan<N> {
        let status = read(TOUCH + 0x3c) & (SCAN_DONE | SCAN_ERROR);
        if status & SCAN_ERROR != 0 {
            write(TOUCH + 0x04, LOOP_MODE);
            write(TOUCH + 0x38, status);
            write(TOUCH + 0x04, LOOP_MODE | 1);
            Scan::Fault
        } else if status != 0 {
            let samples = core::array::from_fn(|channel| read(TOUCH + 0x48 + channel * 4) as u16);
            write(TOUCH + 0x38, status);
            Scan::Complete(samples)
        } else {
            Scan::Pending
        }
    }
}

#[cfg(target_arch = "arm")]
pub use hardware::{initialize, initialize_panel, poll_mapped, sample, sample_panel, start_mapped};

#[cfg(test)]
mod tests {
    use super::{Electrode as E, channel_configuration};

    #[test]
    fn panel_channels_set_the_complete_mapping_and_both_port_masks() {
        assert_eq!(
            channel_configuration(&[
                E::Pc2,
                E::Pc3,
                E::Pc7,
                E::Pc8,
                E::Pc9,
                E::Pb14,
                E::Pc0,
                E::Pb15
            ]),
            (0x120b_a954, 0xc000, 0x038d),
        );
    }

    #[test]
    fn two_key_scan_preserves_existing_mapping_and_port_mask() {
        assert_eq!(channel_configuration(&[E::Pc2, E::Pc3]), (0x54, 0, 0x0c));
    }
}
