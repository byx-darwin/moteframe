//! Read-only identification of the FR8026D onboard SPI NOR.
//! The SRAM probe and the XIP caller use separate entry points. XIP callers
//! provide powered SRAM for each bus command and every unmaskable fault path.
//! The identification result grants no erase, program or protection permissions.

#[cfg(any(test, target_arch = "arm"))]
pub(crate) mod xip;
#[cfg(target_arch = "arm")]
pub use xip::read_jedec_id_xip;

/// An unexpected controller or memory response during identification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// QSPI0 is gated, in the SDK sleep pad state, or uses an incompatible command mode.
    NotReady,
    /// The command or controller remained busy until the shared poll budget expired.
    Timeout,
    /// The two reads disagreed, or the chip returned no manufacturer identity.
    InvalidId,
}

#[cfg(any(test, target_arch = "arm"))]
trait Registers {
    fn setup(&mut self, address: usize) -> u32;
    fn idle(&mut self) -> bool;
    fn read_id_command(&mut self);
    fn data(&mut self) -> u32;
}

#[cfg(any(test, target_arch = "arm"))]
fn check_setup(mut read: impl FnMut(usize) -> u32) -> Result<(), Error> {
    // The clock gate must be read before accessing any QSPI peripheral register.
    // FR802x manual v1.5 §§3.4.13, 3.4.19 and SDK system_fr802x.c sleep entry.
    if read(0xe005_3014) & (1 << 7) == 0
        || (read(0xe005_215c) & 0x0fff == 0x0fff && read(0xe005_2164) & 0x3f == 0)
    {
        return Err(Error::NotReady);
    }
    // SDK driver_qspi.h: reject octal modes, legacy mode, DMA requests, XIP
    // entry and DTR. STIG uses its own opcode; a quad DAC read data phase is
    // compatible with SDK read-ID when the instruction remains single-lane.
    const INCOMPATIBLE: u32 = (3 << 4) | (1 << 8) | (1 << 15) | (3 << 17) | (1 << 24);
    let config = read(0xe00a_4000);
    if config & (INCOMPATIBLE | 1) != 1 || read(0xe00a_4004) & (7 << 8) != 0 {
        return Err(Error::NotReady);
    }

    Ok(())
}

#[cfg(any(test, target_arch = "arm"))]
fn identify(regs: &mut impl Registers, mut polls: usize) -> Result<[u8; 3], Error> {
    fn wait(regs: &mut impl Registers, polls: &mut usize) -> Result<(), Error> {
        while *polls > 0 {
            *polls -= 1;
            if regs.idle() {
                return Ok(());
            }
        }
        Err(Error::Timeout)
    }

    check_setup(|at| regs.setup(at))?;
    wait(regs, &mut polls)?;
    let mut readings = [[0; 3]; 2];
    for reading in &mut readings {
        regs.read_id_command();
        wait(regs, &mut polls)?;
        reading.copy_from_slice(&regs.data().to_le_bytes()[..3]);
    }
    if readings[0] != readings[1] || matches!(readings[0][0], 0 | 0xff) {
        return Err(Error::InvalidId);
    }
    Ok(readings[0])
}

/// Read two matching JEDEC identification replies from the enabled on-chip QSPI0.
/// Bytes are in wire order (manufacturer, type, density); they do not select a
/// writable NOR profile. Each command is a three-byte, read-only 0x9f transaction.
///
/// # Safety
/// Run on FR8026D from SRAM, including interrupt paths, stack and referenced data.
/// The caller exclusively owns QSPI0 and confirms its board routing, powered
/// NOR in ordinary SPI command mode, and clock appropriate for that part.
/// Exclude other bus masters (including DMA and debugger XIP reads) throughout.
/// The local DMA request bit does not cover system DMA accessing mapped Flash.
/// On timeout keep
/// execution in SRAM until the controller is independently confirmed idle.
///
/// # Errors
/// Returns [`Error::NotReady`] if the clock, pad state or command mode is unsuitable,
/// [`Error::Timeout`] on exhaustion of the finite shared poll budget
/// or [`Error::InvalidId`] for an invalid or unstable result.
#[cfg(target_arch = "arm")]
pub unsafe fn read_jedec_id() -> Result<[u8; 3], Error> {
    use core::ptr::{read_volatile, write_volatile};

    // SDK 0.3.6 fr802x.h and driver_qspi.h (STIG command and receive registers).
    const BASE: usize = 0xe00a_4000;
    const COMMAND: *mut u32 = (BASE + 0x90) as *mut u32;
    const READ_LOW: *const u32 = (BASE + 0xa0) as *const u32;
    const RDID: u32 = (0x9f << 24) | (1 << 23) | (2 << 20);
    struct Mmio;
    impl Registers for Mmio {
        fn setup(&mut self, address: usize) -> u32 {
            // SAFETY: identify uses aligned readable system registers first and
            // reads the QSPI configuration only while its peripheral clock is enabled.
            unsafe { read_volatile(address as *const u32) }
        }

        fn idle(&mut self) -> bool {
            // SAFETY: The caller supplies exclusive access to enabled QSPI0.
            unsafe {
                read_volatile(COMMAND) & 3 == 0 && read_volatile(BASE as *const u32) >> 31 == 1
            }
        }
        fn read_id_command(&mut self) {
            // SAFETY: Each issued command is read-only; both writes target STIG control.
            unsafe {
                write_volatile(COMMAND, RDID);
                write_volatile(COMMAND, RDID | 1);
            }
        }
        fn data(&mut self) -> u32 {
            // SAFETY: The controller completed this command before the data read.
            unsafe { read_volatile(READ_LOW) }
        }
    }
    identify(&mut Mmio, 100_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Probe {
        samples: [u32; 2],
        override_register: Option<(usize, u32)>,
        config_reads: usize,
        pad_inputs: u32,
        commands: usize,
        polls: usize,
        stall_after: usize,
    }

    impl Probe {
        fn new(samples: [u32; 2]) -> Self {
            Self {
                samples,
                override_register: None,
                config_reads: 0,
                pad_inputs: 0x3f,
                commands: 0,
                polls: 0,
                stall_after: usize::MAX,
            }
        }
    }

    impl Registers for Probe {
        fn setup(&mut self, address: usize) -> u32 {
            self.config_reads += 1;
            if let Some((reg, value)) = self.override_register
                && address == reg
            {
                return value;
            }
            match address {
                0xe005_3014 => 1 << 7,
                0xe005_215c => 0,
                0xe005_2164 => self.pad_inputs,
                0xe00a_4000 => 1 | (1 << 7), // enabled, direct access available
                0xe00a_4004 => 2 << 16 | 0x6b, // 1-1-4 direct read, ordinary opcode phase
                _ => panic!("unexpected register {address:#x}"),
            }
        }

        fn idle(&mut self) -> bool {
            self.polls += 1;
            self.commands < self.stall_after
        }
        fn read_id_command(&mut self) {
            self.commands += 1;
        }
        fn data(&mut self) -> u32 {
            self.samples[self.commands - 1]
        }
    }

    #[test]
    fn identifies_unknown_nor_in_wire_order_without_baking_in_a_vendor() {
        let mut probe = Probe::new([0xff16_4037, 0x0016_4037]);
        assert_eq!(identify(&mut probe, 8), Ok([0x37, 0x40, 0x16]));
        assert_eq!(probe.commands, 2);

        // Single-lane commands do not require every pad to match a reference board.
        let mut probe = Probe::new([0x0016_4037; 2]);
        probe.override_register = Some((0xe005_215c, 3 << 10));
        probe.pad_inputs = 0x0f;
        assert_eq!(identify(&mut probe, 8), Ok([0x37, 0x40, 0x16]));
    }

    #[test]
    fn incompatible_settings_issue_no_flash_command() {
        let settings = [
            (0xe005_3014, 0),
            (0xe005_215c, 0xfff),
            (0xe00a_4000, 0),
            (0xe00a_4004, 1 << 8),  // dual-lane instruction
            (0xe00a_4004, 1 << 10), // DDR
        ];
        let modes = [4, 5, 8, 15, 17, 18, 24].map(|bit| (0xe00a_4000, 1 | 1 << bit));
        for (address, value) in settings.into_iter().chain(modes) {
            let mut probe = Probe::new([0x0016_4037; 2]);
            probe.override_register = Some((address, value));
            probe.pad_inputs = 0;
            assert_eq!(identify(&mut probe, 8), Err(Error::NotReady));
            assert_eq!((probe.commands, probe.polls), (0, 0));
            if address == 0xe005_3014 {
                assert_eq!(probe.config_reads, 1, "clock-gated register access");
            }
        }
    }

    #[test]
    fn rejects_floating_and_inconsistent_identification() {
        for samples in [[0; 2], [u32::MAX; 2], [0x0016_4037, 0x0016_2037]] {
            assert_eq!(identify(&mut Probe::new(samples), 8), Err(Error::InvalidId));
        }
    }

    #[test]
    fn controller_busy_before_or_after_command_returns_within_one_budget() {
        for issued in [0, 1, 2] {
            let mut probe = Probe::new([0x0016_4037; 2]);
            probe.stall_after = issued;
            assert_eq!(identify(&mut probe, 8), Err(Error::Timeout));
            assert_eq!(probe.polls, 8);
            assert_eq!(probe.commands, issued);
        }
    }
}
