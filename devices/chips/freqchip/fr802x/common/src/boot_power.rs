//! Read-only evidence that startup applied the reference CP and PMU settings.

/// Startup power evidence could not be established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Error {
    /// The eFuse SISO or PMU serial port clock could not be enabled.
    Clock = 47,
    /// The eFuse interface is occupied or has stale completion state.
    FuseBusy = 48,
    /// The eFuse read did not finish by the deadline.
    FuseTimeout = 49,
    /// The original CP data is absent or invalid for this policy.
    FactoryData = 50,
    /// A PMU serial read did not finish.
    PmuAccess = 51,
    /// PMU readback does not match the supported startup power policy.
    PmuMismatch = 52,
}

const SISO_CTRL: usize = 0xe00e_0000;
const SISO_TIMING: usize = SISO_CTRL + 4;
const FREE_COUNTER_US: usize = 0xe00c_0004;
const GO: u32 = 1;
const WRITE: u32 = 2;
const DONE: u32 = 4;
const WAIT_US: u32 = 30_000;
const POLL_LIMIT: u32 = 1 << 18;

fn read_siso(mut access: impl FnMut(usize, Option<u32>) -> u32) -> Result<[u32; 4], Error> {
    let status = access(SISO_CTRL, None);
    if status & (GO | WRITE) != 0 {
        return Err(Error::FuseBusy);
    }
    if status & DONE != 0 {
        acknowledge(&mut access)?;
    }
    access(SISO_TIMING, Some(0x2401));
    let start = access(FREE_COUNTER_US, None);
    access(SISO_CTRL, Some(GO));
    for _ in 0..POLL_LIMIT {
        let status = access(SISO_CTRL, None);
        if status & WRITE != 0 {
            return Err(Error::FuseBusy);
        }
        let elapsed = start.wrapping_sub(access(FREE_COUNTER_US, None));
        if elapsed >= WAIT_US {
            break;
        }
        if status & (DONE | GO) == DONE {
            acknowledge(&mut access)?;
            return Ok(core::array::from_fn(|n| {
                access(SISO_CTRL + 8 + 4 * n, None)
            }));
        }
    }
    Err(Error::FuseTimeout)
}

fn acknowledge(access: &mut impl FnMut(usize, Option<u32>) -> u32) -> Result<(), Error> {
    // DONE is write-one-to-clear. Never echo an action bit read from CTRL.
    access(SISO_CTRL, Some(DONE));
    if access(SISO_CTRL, None) & (DONE | GO | WRITE) != 0 {
        return Err(Error::FuseBusy);
    }
    Ok(())
}

fn verify_power(cp: [u32; 4], mut read: impl FnMut(u8) -> Option<u32>) -> Result<(), Error> {
    let [analog, _, _, supply] = cp;
    let buck = (analog >> 21) & 7;
    if analog == 0 || cp == [u32::MAX; 4] || buck == 0 {
        return Err(Error::FactoryData);
    }
    // SDK v0.3.6 FR802x reference policy: PKVDD 1100 mV,
    // SRAM_PKVDD 850 mV, DLDO 1150 mV. Settings are clamped per rail.
    let pk = (19 - (supply & 15)).min(15);
    let sram = (14_u32).saturating_sub((supply >> 4) & 15);
    let dldo = (9 - ((supply >> 8) & 7)).min(7);
    let bbg = ((analog >> 10) & 7) << 5 | ((analog >> 5) & 31);
    for (register, mask, expected) in [
        (0xc1, 0x1f, analog & 31),      // SBG_CTRL
        (0xc3, 0xff, bbg),              // BBG_CTRL
        (0xc5, 0xff, (pk << 4) | sram), // PKVDD_CFG
        (0xd8, 7, buck - 1),            // BUCK_CFG_6
        (0xd9, 7, buck - 1),            // SYSLDO_CTRL
        (0xda, 7, dldo),                // DLDO_CTRL
        (0xc4, 0xfc, 0xfc),             // PKVDD_EN, normal reference
        (0xfd, 0xff, 0x3c),             // RFBG_CTRL
    ] {
        if read(register).ok_or(Error::PmuAccess)? & mask != expected {
            return Err(Error::PmuMismatch);
        }
    }
    Ok(())
}

/// Verify the reference FR802x CP trim and PMU settings before starting RF.
///
/// # Safety
/// The caller runs in privileged Thread mode, owns eFuse SISO, FRSPIM and
/// their clock bits, and excludes other masters. All PMU clients must use the
/// same critical section. The board must qualify this reference BUCK/supply
/// configuration for its silicon and confirm the buses and clock source.
///
/// # Errors
/// Rejects a busy or timed-out fuse read, invalid factory data, an unavailable
/// PMU or a register mismatch. Finite polls also cover a stopped timer.
#[cfg(target_arch = "arm")]
pub unsafe fn verify_hardware() -> Result<(), Error> {
    const EPB_CLOCK: usize = 0xe005_3014;
    const SISO_CLOCK: u32 = 1 << 12;
    const FRSPIM_CLOCK: u32 = 1 << 3;
    const FRSPIM_CTRL: usize = 0xe008_0000;
    const CLOCKS: u32 = SISO_CLOCK | FRSPIM_CLOCK;

    critical_section::with(|_| {
        let previous = mmio(EPB_CLOCK, None);
        let enabled = if previous & CLOCKS == CLOCKS {
            previous
        } else {
            mmio(EPB_CLOCK, Some(previous | CLOCKS));
            mmio(EPB_CLOCK, None)
        };
        let result = if enabled & CLOCKS == CLOCKS {
            read_siso(mmio).and_then(|cp| {
                verify_power(cp, |reg| {
                    // SAFETY: This code owns the enabled port throughout the
                    // check and holds the same critical section used by exchange.
                    unsafe { crate::pmu::exchange(reg, None) }
                })
            })
        } else {
            Err(Error::Clock)
        };

        // Keep the clock of an unfinished command running after a timeout.
        let mut added = enabled & !previous & CLOCKS;
        if added & SISO_CLOCK != 0 && mmio(SISO_CTRL, None) & (GO | WRITE) != 0 {
            added &= !SISO_CLOCK;
        }
        if added & FRSPIM_CLOCK != 0 && mmio(FRSPIM_CTRL, None) & 1 != 0 {
            added &= !FRSPIM_CLOCK;
        }
        if added != 0 {
            mmio(EPB_CLOCK, Some(mmio(EPB_CLOCK, None) & !added));
        }
        result
    })
}

#[cfg(target_arch = "arm")]
fn mmio(address: usize, write: Option<u32>) -> u32 {
    // SAFETY: Private calls use aligned registers under verify_hardware's
    // ownership and clock contract. None of the write sites program eFuse.
    unsafe {
        let address = address as *mut u32;
        if let Some(value) = write {
            address.write_volatile(value);
            0
        } else {
            address.read_volatile()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DONE, Error, FREE_COUNTER_US, GO, SISO_CTRL, SISO_TIMING, WRITE, read_siso, verify_power,
    };

    const CP: [u32; 4] = [0x12 | (7 << 5) | (3 << 10) | (5 << 21), 0, 0, 0x069f];

    fn pmu() -> [u8; 256] {
        let mut regs = [0; 256];
        regs[0xc1] = 0xb2;
        regs[0xc3] = 0x67;
        regs[0xc5] = 0x45;
        regs[0xd8] = 0x94;
        regs[0xd9] = 0xa4;
        regs[0xda] = 0x83;
        regs[0xc4] = 0xfc;
        regs[0xfd] = 0x3c;
        regs
    }

    #[derive(Default)]
    struct Fuse {
        control: u32,
        remaining: u32,
        countdown: u32,
        step_us: u32,
        reads: usize,
        starts: u8,
        acks: u8,
        keep_done: bool,
    }

    impl Fuse {
        fn access(&mut self, address: usize, value: Option<u32>) -> u32 {
            if let Some(value) = value {
                match (address, value) {
                    (SISO_TIMING, 0x2401) => (),
                    (SISO_CTRL, DONE) => {
                        self.acks += 1;
                        if !self.keep_done {
                            self.control &= !DONE;
                        }
                    }
                    (SISO_CTRL, GO) => {
                        assert_eq!(self.control, 0);
                        self.starts += 1;
                        self.control = GO;
                    }
                    _ => panic!("unexpected eFuse write"),
                }
                return 0;
            }
            match address {
                SISO_CTRL => {
                    if self.control == GO && self.remaining != 0 {
                        self.remaining -= 1;
                        if self.remaining == 0 {
                            self.control = DONE;
                        }
                    }
                    self.control
                }
                FREE_COUNTER_US => {
                    self.countdown = self.countdown.wrapping_sub(self.step_us);
                    self.countdown
                }
                _ => {
                    let index = (address - SISO_CTRL - 8) / 4;
                    assert_eq!(self.control, 0);
                    assert_eq!(index, self.reads);
                    self.reads += 1;
                    CP[index]
                }
            }
        }
    }

    #[test]
    fn acknowledges_a_stale_done_and_reads_one_fresh_record_across_wrap() {
        let mut fuse = Fuse {
            control: DONE,
            remaining: 4,
            countdown: 1,
            step_us: 8,
            ..Fuse::default()
        };
        assert_eq!(read_siso(|a, v| fuse.access(a, v)), Ok(CP));
        assert_eq!((fuse.starts, fuse.acks, fuse.reads), (1, 2, 4));
    }

    #[test]
    fn rejects_busy_or_unclearable_status_without_starting_a_read() {
        for control in [WRITE, GO, DONE] {
            let mut fuse = Fuse {
                control,
                keep_done: true,
                ..Fuse::default()
            };
            assert_eq!(read_siso(|a, v| fuse.access(a, v)), Err(Error::FuseBusy));
            assert_eq!((fuse.starts, fuse.reads), (0, 0));
        }
    }

    #[test]
    fn times_out_on_an_unfinished_read_with_a_running_or_frozen_timer() {
        for step_us in [1000, 0] {
            let mut fuse = Fuse {
                step_us,
                ..Fuse::default()
            };
            assert_eq!(read_siso(|a, v| fuse.access(a, v)), Err(Error::FuseTimeout));
            assert_eq!((fuse.starts, fuse.acks, fuse.reads), (1, 0, 0));
        }
    }

    #[test]
    fn compares_cp_rails_and_reference_power_state_without_writing() {
        let mut regs = pmu();
        assert_eq!(
            verify_power(CP, |addr| Some(u32::from(regs[usize::from(addr)]))),
            Ok(())
        );
        for addr in [0xc1, 0xc3, 0xc5, 0xd8, 0xd9, 0xda, 0xc4, 0xfd] {
            regs[addr] ^= 0x04;
            assert_eq!(
                verify_power(CP, |reg| Some(u32::from(regs[usize::from(reg)]))),
                Err(Error::PmuMismatch)
            );
            regs[addr] ^= 0x04;
        }
    }

    #[test]
    fn rejects_blank_or_invalid_cp_before_observing_pmu_and_preserves_read_failure() {
        for cp in [[0; 4], [u32::MAX; 4], [CP[0] & !(7 << 21), 0, 0, CP[3]]] {
            assert_eq!(
                verify_power(cp, |_| panic!("unexpected PMU read")),
                Err(Error::FactoryData)
            );
        }
        assert_eq!(verify_power(CP, |_| None), Err(Error::PmuAccess));
    }
}
