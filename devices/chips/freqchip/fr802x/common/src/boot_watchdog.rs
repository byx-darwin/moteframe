//! FR802x PMU independent watchdog for a supervised trial boot.
//!
//! Register fields follow the `FR802x` reference manual §§3.2 and 15.3–15.4 and
//! SDK v0.3.6 `driver_pmu_iwdt.c` and `driver_frspim.c`.

const PMU_SYSCFG: u8 = 0x00;
const PMU_RST_CFG: u8 = 0x03;
const PMU_CLK_EN: u8 = 0x04;
const IWDT_CONTROL: u8 = 0x10;
const IWDT_TIMEOUT: u8 = 0x11;
const IWDT_COUNT: u8 = 0x13;

const INTERNAL_RC_ENABLE: u32 = 1 << 7;
const IWDT_CLOCK_INTERNAL_RC: u32 = 1 << 2;
const IWDT_RESET_DISABLE: u32 = 1 << 1;
const IWDT_CLOCK_ENABLE: u32 = 1 << 1;
const IWDT_READ_CONFIGURED: u32 = 1 << 7;
const IWDT_SAMPLE: u32 = 1 << 5;
const IWDT_CLEAR: u32 = 1 << 4;
const IWDT_INTERRUPT_ENABLE: u32 = 1 << 1;
const IWDT_ENABLE: u32 = 1;

// The two counts are sequential. 320,000 ticks gives roughly 5–10 seconds
// at 64–32 kHz, plus the short, nonzero second countdown that triggers reset.
const TRIAL_COUNT: u32 = 320_000;
const RESET_COUNT: u32 = 0x0fff;

fn update_byte(
    exchange: &mut impl FnMut(u8, u8, Option<u32>) -> Option<u32>,
    address: u8,
    clear: u32,
    set: u32,
) -> Option<()> {
    let current = exchange(address, 1, None)?;
    exchange(address, 1, Some((current & !clear) | set))?;
    (exchange(address, 1, None)? & (clear | set) == set).then_some(())
}

fn arm_watchdog(mut exchange: impl FnMut(u8, u8, Option<u32>) -> Option<u32>) -> Option<()> {
    let control = exchange(IWDT_CONTROL, 1, None)?;
    if control & IWDT_ENABLE != 0 {
        return None;
    }
    let strobe = IWDT_SAMPLE | IWDT_CLEAR;
    let control = control & !(strobe | IWDT_INTERRUPT_ENABLE);
    let checked = IWDT_READ_CONFIGURED | IWDT_INTERRUPT_ENABLE | IWDT_ENABLE;
    exchange(IWDT_CONTROL, 1, Some(control | IWDT_READ_CONFIGURED))?;
    if exchange(IWDT_CONTROL, 1, None)? & checked != IWDT_READ_CONFIGURED {
        return None;
    }
    exchange(IWDT_COUNT, 4, Some(TRIAL_COUNT))?;
    exchange(IWDT_TIMEOUT, 2, Some(RESET_COUNT))?;
    if exchange(IWDT_COUNT, 4, None)? != TRIAL_COUNT
        || exchange(IWDT_TIMEOUT, 2, None)? != RESET_COUNT
    {
        return None;
    }
    // On the FR8029D EVB the dedicated input left the live counter at zero.
    // Use the PMU system clock selected at boot, as in the SDK example.
    update_byte(
        &mut exchange,
        PMU_SYSCFG,
        IWDT_CLOCK_INTERNAL_RC,
        INTERNAL_RC_ENABLE,
    )?;
    update_byte(&mut exchange, PMU_RST_CFG, IWDT_RESET_DISABLE, 0)?;
    update_byte(&mut exchange, PMU_CLK_EN, 0, IWDT_CLOCK_ENABLE)?;
    let armed = control | IWDT_ENABLE;
    exchange(IWDT_CONTROL, 1, Some(armed))?;
    (exchange(IWDT_CONTROL, 1, None)? & checked == armed & checked).then_some(())
}

fn disarm_watchdog(mut exchange: impl FnMut(u8, u8, Option<u32>) -> Option<u32>) -> Option<()> {
    // Clear control strobes in the write value while checking the persistent
    // enable bits. Keep the shared RC clock running for other PMU peripherals.
    let control = exchange(IWDT_CONTROL, 1, None)?
        & !(IWDT_ENABLE | IWDT_INTERRUPT_ENABLE | IWDT_SAMPLE | IWDT_CLEAR);
    exchange(IWDT_CONTROL, 1, Some(control))?;
    if exchange(IWDT_CONTROL, 1, None)? & (IWDT_ENABLE | IWDT_INTERRUPT_ENABLE) != 0 {
        return None;
    }
    update_byte(&mut exchange, PMU_CLK_EN, IWDT_CLOCK_ENABLE, 0)
}

#[cfg(target_arch = "arm")]
pub use hardware::{arm, disarm};

#[cfg(target_arch = "arm")]
core::arch::global_asm!(include_str!("boot_handoff.s"), options(raw));

/// Transfer control to a verified application in the same Cortex-M33 security
/// state with maskable interrupts disabled and two external IRQ banks cleared.
///
/// # Safety
/// Run in privileged Thread mode with no active bus masters. The caller has
/// authenticated the complete image and checked its aligned mapped vector
/// table, initial stack and Thumb reset target. Its memory remains immutable.
#[cfg(target_arch = "arm")]
pub unsafe fn handoff(table: u32) -> ! {
    unsafe extern "C" {
        fn fr802x_chainload(table: u32) -> !;
    }
    // SAFETY: The caller established vector validity and exclusive CPU handoff.
    unsafe { fr802x_chainload(table) }
}

#[cfg(target_arch = "arm")]
mod hardware {
    use super::{arm_watchdog, disarm_watchdog};
    use core::{
        arch::asm,
        ptr::{read_volatile, write_volatile},
    };

    const EPB_CLOCK_ENABLE: usize = 0xe005_3014;
    const FRSPIM_CLOCK_ENABLE: u32 = 1 << 3;
    const FRSPIM_CTRL: usize = 0xe008_0000;
    const FRSPIM_WDATA: usize = FRSPIM_CTRL + 4;
    const FRSPIM_RDATA: usize = FRSPIM_CTRL + 8;
    const FRSPIM_GO: u32 = 1;
    const FRSPIM_DONE: u32 = 1 << 1;
    const FRSPIM_WRITE: u32 = 1 << 8;
    const POLL_LIMIT: usize = 4096;

    /// Arm one trial countdown and verify its configuration. A failed transfer
    /// after the final enable write may leave the watchdog running.
    ///
    /// # Safety
    /// Run in privileged Thread mode on an FR802x with this PMU map, with exclusive FRSPIM and
    /// PMU watchdog ownership and no active Flash command. Confirm the board's PMU system
    /// clock is running and its reset route is qualified before using it for rollback.
    #[must_use]
    pub unsafe fn arm() -> bool {
        // SAFETY: The caller supplies the privileged and exclusive board context.
        unsafe { with_port(true) }
    }

    /// Stop the trial countdown and verify that it is disabled.
    ///
    /// # Safety
    /// Run in privileged Thread mode on an FR802x with this PMU map, with exclusive FRSPIM and
    /// PMU watchdog ownership and no active Flash command. Confirm the board's PMU system
    /// clock is running and its reset route is qualified before using it for rollback.
    #[must_use]
    pub unsafe fn disarm() -> bool {
        // SAFETY: The caller supplies the privileged and exclusive board context.
        unsafe { with_port(false) }
    }

    unsafe fn with_port(arm: bool) -> bool {
        let prior_mask: u32;
        // SAFETY: Caller runs privileged. Keep maskable interrupt activity out
        // of the read-modify-write sequences and restore its prior state.
        unsafe {
            asm!(
                "mrs {mask}, PRIMASK",
                "cpsid i",
                mask = out(reg) prior_mask,
                options(nostack, preserves_flags),
            );
        }
        // SAFETY: These fixed registers belong to the exclusive FR802x port
        // and its clock. The IRQ mask remains active through clock restoration.
        let result = unsafe {
            let epb = EPB_CLOCK_ENABLE as *mut u32;
            let original = read_volatile(epb);
            let originally_enabled = original & FRSPIM_CLOCK_ENABLE != 0;
            if !originally_enabled {
                write_volatile(epb, original | FRSPIM_CLOCK_ENABLE);
            }
            let enabled = read_volatile(epb) & FRSPIM_CLOCK_ENABLE != 0;
            let exchange = |address, width, value| transfer(address, width, value);
            let result = if !enabled {
                None
            } else if arm {
                arm_watchdog(exchange)
            } else {
                disarm_watchdog(exchange)
            };
            // A timed-out transfer can still be running. In that case leave
            // its bus clock on so hardware can finish it independently.
            if enabled
                && !originally_enabled
                && read_volatile(FRSPIM_CTRL as *const u32) & FRSPIM_GO == 0
            {
                write_volatile(epb, read_volatile(epb) & !FRSPIM_CLOCK_ENABLE);
            }
            result.is_some()
        };
        // SAFETY: Restore only the interrupt mask saved above on this core.
        unsafe {
            asm!("msr PRIMASK, {}", in(reg) prior_mask, options(nostack, preserves_flags));
        }
        result
    }

    unsafe fn transfer(address: u8, width: u8, value: Option<u32>) -> Option<u32> {
        // SAFETY: The caller owns the enabled FRSPIM peripheral throughout
        // this transfer and serializes access across all PMU clients.
        unsafe {
            let control = FRSPIM_CTRL as *mut u32;
            (0..POLL_LIMIT).find(|_| read_volatile(control) & FRSPIM_GO == 0)?;
            // Channel 0 addresses the PMU. SDK sets the clock ratio field to 0.
            let mut command = (u32::from(address) << 16) | (u32::from(width) << 4) | FRSPIM_GO;
            if let Some(value) = value {
                write_volatile(FRSPIM_WDATA as *mut u32, value);
                command |= FRSPIM_WRITE;
            }
            write_volatile(control, command);
            (0..POLL_LIMIT)
                .find(|_| read_volatile(control) & (FRSPIM_GO | FRSPIM_DONE) == FRSPIM_DONE)?;
            if value.is_some() {
                return Some(0);
            }
            let mask = match width {
                1 => u32::from(u8::MAX),
                2 => u32::from(u16::MAX),
                _ => u32::MAX,
            };
            Some(read_volatile(FRSPIM_RDATA as *const u32) & mask)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{arm_watchdog, disarm_watchdog};

    struct Pmu {
        registers: [u32; 0x17],
        lose_timeout_write: bool,
    }

    impl Pmu {
        fn reset() -> Self {
            let mut registers = [0; 0x17];
            registers[0x00] = 0x45;
            registers[0x03] = 0x43;
            registers[0x04] = 0x05;
            registers[0x10] = 2;
            Self {
                registers,
                lose_timeout_write: false,
            }
        }

        fn exchange(&mut self, address: u8, width: u8, value: Option<u32>) -> u32 {
            let index = usize::from(address);
            match address {
                0x11 => assert_eq!(width, 2),
                0x13 => assert_eq!(width, 4),
                _ => assert_eq!(width, 1),
            }
            if let Some(value) = value {
                if address == 0x10 && value & 1 != 0 {
                    assert_ne!(self.registers[0x11], 0);
                    assert_ne!(self.registers[0x13], 0);
                    assert_eq!(self.registers[0] & 0x84, 0x80);
                    assert_eq!(self.registers[3] & 2, 0);
                    assert_eq!(self.registers[4] & 2, 2);
                }
                if address != 0x11 || !self.lose_timeout_write {
                    self.registers[index] = value;
                }
                return 0;
            }
            if address == 0x13 && self.registers[0x10] & 0x80 == 0 {
                return 0;
            }
            self.registers[index]
        }
    }

    #[test]
    fn starts_only_with_verified_configured_counts_and_preserves_other_clocks() {
        let mut pmu = Pmu::reset();
        assert_eq!(
            arm_watchdog(|a, w, v| Some(pmu.exchange(a, w, v))),
            Some(())
        );
        assert_eq!(pmu.registers[0x00], 0xc1);
        assert_eq!(pmu.registers[0x03], 0x41);
        assert_eq!(pmu.registers[0x04], 0x07);
        assert_eq!(pmu.registers[0x10], 1);
        assert_eq!(pmu.registers[0x11], 4_095);
        assert_eq!(pmu.registers[0x13], 320_000);
    }

    #[test]
    fn failed_count_readback_leaves_the_watchdog_disabled() {
        let mut pmu = Pmu::reset();
        pmu.lose_timeout_write = true;
        assert_eq!(arm_watchdog(|a, w, v| Some(pmu.exchange(a, w, v))), None);
        assert_eq!(pmu.registers[0x10] & 1, 0);
        assert_eq!(pmu.registers[0x04], 0x05);
    }

    #[test]
    fn stops_only_the_watchdog() {
        let mut pmu = Pmu::reset();
        assert_eq!(
            arm_watchdog(|a, w, v| Some(pmu.exchange(a, w, v))),
            Some(())
        );
        assert_eq!(
            disarm_watchdog(|a, w, v| Some(pmu.exchange(a, w, v))),
            Some(())
        );
        assert_eq!(pmu.registers[0x10], 0);
        assert_eq!(pmu.registers[0x04], 0x05);
        assert_eq!(pmu.registers[0x00], 0xc1);
    }
}
