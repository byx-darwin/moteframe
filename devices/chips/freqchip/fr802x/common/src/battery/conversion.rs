use super::{AdcError, Error};

#[derive(Copy, Clone, PartialEq, Eq)]
enum Input {
    Battery,
    Pc1,
}

trait Bus {
    fn read(&mut self, at: usize) -> u32;
    fn write(&mut self, at: usize, value: u32);
    fn pmu(&mut self, reg: u8, value: Option<u32>) -> Option<u32>;
    fn settle(&mut self);
}

const ADC: usize = 0x500e_0000;
const ASP: usize = 0x500f_0000;
const SYS: usize = 0xe005_3000;

fn update(bus: &mut impl Bus, at: usize, mask: u32, bits: u32) -> u32 {
    let was = bus.read(at);
    bus.write(at, (was & !mask) | (bits & mask));
    was
}

// Exclusive ownership of the converter, clock and analog domain is required
// throughout; restore the previous bridge/leaf gates in reverse order.
fn sample(bus: &mut impl Bus, polls: u32) -> Result<u16, Error> {
    sample_input(bus, polls, Input::Battery).map_err(|e| {
        if e.restore_uncertain {
            Error::Restore
        } else {
            e.first
        }
    })
}

fn sample_input(bus: &mut impl Bus, polls: u32, input: Input) -> Result<u16, AdcError> {
    let bridge = update(bus, SYS + 0xc, 1 << 6, 1 << 6);
    let serial = update(bus, SYS + 0x14, 8, 8);
    let gates = update(bus, SYS + 0x24, 3 << 14, 3 << 14);
    let result =
        if bus.read(ADC) & 3 != 0 || bus.read(ADC + 0x4c) & 0x100 != 0 || bus.read(ADC + 0x54) != 0
        {
            Err(AdcError {
                first: Error::Busy,
                restore_uncertain: false,
            })
        } else {
            with_power(bus, polls, input)
        };
    update(bus, SYS + 0x24, 3 << 14, gates);
    // On an uncertain PMU transaction leave its clock on for recovery.
    if !result.as_ref().is_err_and(|e| e.restore_uncertain) {
        update(bus, SYS + 0x14, 8, serial);
    }
    update(bus, SYS + 0xc, 1 << 6, bridge);
    result
}

fn with_power(bus: &mut impl Bus, polls: u32, input: Input) -> Result<u16, AdcError> {
    let unreadable = AdcError {
        first: Error::Restore,
        restore_uncertain: true,
    };
    let p0 = bus.pmu(0xee, None).ok_or(unreadable)?;
    let p1 = bus.pmu(0xef, None).ok_or(unreadable)?;
    // SARADC, shared bias, ASP and VBAT sensor; leave other analog rails intact.
    let result = if bus.pmu(0xee, Some((p0 & !0x10) | 1)).is_some()
        && bus
            .pmu(
                0xef,
                Some(p1 | if input == Input::Battery { 0x8b } else { 0x89 }),
            )
            .is_some()
    {
        convert(bus, polls, input)
    } else {
        Err(Error::Timeout)
    };
    let r1 = bus.pmu(0xef, Some(p1)).is_some() && bus.pmu(0xef, None) == Some(p1);
    let r0 = bus.pmu(0xee, Some(p0)).is_some() && bus.pmu(0xee, None) == Some(p0);
    if r1 && r0 {
        result.map_err(|first| AdcError {
            first,
            restore_uncertain: false,
        })
    } else {
        Err(AdcError {
            first: result.err().unwrap_or(Error::Restore),
            restore_uncertain: true,
        })
    }
}

fn convert(bus: &mut impl Bus, polls: u32, input: Input) -> Result<u16, Error> {
    let sel = update(bus, SYS + 0x18, 1 << 20, 0);
    let div = update(bus, SYS + 0x20, 15 << 8, 0);
    bus.settle(); // Allow the newly powered analog rails to stabilize before enabling pads.
    let analog = update(
        bus,
        ASP + 4,
        0x162,
        if input == Input::Battery { 0x42 } else { 0x40 },
    ); // pads, VBAT sensor; power on
    bus.settle();
    update(bus, ASP + 4, 1 << 8, 1 << 8);
    let divider = (input == Input::Battery).then(|| update(bus, ASP + 0x28, 3 << 14, 0)); // VBAT/4
    let reference = update(bus, ASP + 0x4c, 7 << 8, 0); // IOLDO
    let cycles = update(bus, ASP + 0x50, 15 << 4, 15 << 4);
    let control = bus.read(ADC);
    // The caller owns the idle ADC configuration/FIFO. Never restore active starts.
    bus.write(ADC, 0);
    bus.write(ADC, 1 << 7);
    let result = if (0..polls).any(|_| bus.read(ADC) & (1 << 7) != 0) {
        bus.write(ADC, 0x88);
        bus.write(ADC, 0x90);
        bus.write(ADC, 0x7e80);
        bus.write(ADC + 4, 0x0c); // slot 0 only, FIFO bound to slot 0
        bus.write(ADC + 8, 0);
        bus.write(ADC + 0xc, 0xff0c);
        // Single-ended input is selected in both mux fields (SDK v0.3.6 driver_saradc).
        bus.write(
            ADC + 0x64,
            if input == Input::Battery {
                0x1f1f
            } else {
                0x1313
            },
        );
        bus.write(ADC + 0x58, 0);
        bus.write(ADC + 0x5c, 1 << 5);
        if bus.read(ADC + 0x54) != 0 {
            Err(Error::Busy)
        } else {
            bus.write(ADC, 0x7e81);
            (0..polls)
                .find_map(|_| {
                    if bus.read(ADC + 0x60) & (1 << 5) != 0 {
                        Some(Err(Error::Timeout))
                    } else if bus.read(ADC + 0x54) != 0 {
                        Some(Ok((bus.read(ADC + 0x48) & 0xfff) as u16))
                    } else {
                        None
                    }
                })
                .unwrap_or(Err(Error::Timeout))
        }
    } else {
        Err(Error::Timeout)
    };
    // The conversion used the free-running slot. Stop it before emptying any
    // further samples produced between the first result and the stop.
    bus.write(ADC, 0x7e80);
    bus.write(ADC, 0x7e90);
    bus.write(ADC, control & !3);
    update(bus, ASP + 0x50, 15 << 4, cycles);
    update(bus, ASP + 0x4c, 7 << 8, reference);
    if let Some(divider) = divider {
        update(bus, ASP + 0x28, 3 << 14, divider);
    }
    update(bus, ASP + 4, 0x162, analog);
    update(bus, SYS + 0x20, 15 << 8, div);
    update(bus, SYS + 0x18, 1 << 20, sel);
    result
}

#[cfg(target_arch = "arm")]
struct Hardware;
#[cfg(target_arch = "arm")]
impl Bus for Hardware {
    fn read(&mut self, at: usize) -> u32 {
        // SAFETY: Internal aligned registers; read_raw's caller owns the peripherals.
        unsafe { (at as *const u32).read_volatile() }
    }
    fn write(&mut self, at: usize, value: u32) {
        // SAFETY: Same fixed register set and ownership as read.
        unsafe { (at as *mut u32).write_volatile(value) }
    }
    fn pmu(&mut self, reg: u8, value: Option<u32>) -> Option<u32> {
        // Leave a timed-out transaction alone until the port is demonstrably idle.
        (0..512).find(|_| self.read(0xe008_0000) & 1 == 0)?;
        // SAFETY: sample enabled the serial clock; the caller owns the PMU port.
        unsafe { crate::pmu::exchange(reg, value) }
    }
    fn settle(&mut self) {
        for _ in 0..512 {
            core::hint::spin_loop();
        }
    }
}

/// Take one raw, unsigned 12-bit VBAT/4 sample referenced to IOLDO.
///
/// # Safety
/// The sole caller owns the idle SARADC (including its FIFO, IRQ, and complete
/// configuration), ASP, shared clock registers and PMU analog power domain.
/// No microphone, TouchKey or DMA may operate on these resources concurrently.
/// Supply a stable 24 MHz reference. The next ADC user must initialize its own
/// configuration. On Restore, reinitialize the analog domain before reuse.
///
/// # Errors
/// Reports an active converter, timeout, or uncertain power restoration.
#[cfg(target_arch = "arm")]
pub unsafe fn read_raw() -> Result<u16, Error> {
    sample(&mut Hardware, 16384)
}

/// Read one unsigned external PC1 sample without enabling the internal VBAT sensor.
/// ADC_CH_MAP_PORTC_1 is 19 in the FR802x SDK v0.3.6 SARADC channel enumeration.
/// # Safety
/// Meet every clock, power and exclusive-converter condition of read_raw. PC1 must be
/// bonded, high impedance, analog-safe, its digital input disabled and its source settled.
/// # Errors
/// Returns the first failed operation and whether the analog domain needs recovery.
#[cfg(target_arch = "arm")]
pub unsafe fn read_pc1() -> Result<u16, AdcError> {
    sample_input(&mut Hardware, 16384, Input::Pc1)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Model {
        regs: BTreeMap<usize, u32>,
        power: [u32; 2],
        completion: bool,
        external: bool,
        restored: bool,
        fail_restore: bool,
    }
    impl Bus for Model {
        fn read(&mut self, at: usize) -> u32 {
            let ctrl = *self.regs.get(&ADC).unwrap_or(&0);
            if at == ADC + 0x54 && self.completion && ctrl & 1 != 0 {
                if self.external {
                    assert_eq!(self.regs[&(ADC + 0x64)], 0x1313);
                    assert_eq!(self.regs[&(ASP + 4)] & 0x42, 0x40);
                    assert_eq!(self.power[1] & 0x8b, 0x89);
                    assert_eq!(self.regs[&(ASP + 0x28)] & 0xc000, 0xc000);
                    return 1;
                }
                assert_eq!(self.regs[&(ADC + 0x64)], 0x1f1f);
                assert_eq!(self.regs[&(ASP + 0x28)] & 0xc000, 0);
                assert_eq!(self.regs[&(ASP + 4)] & 2, 2);
                return 1;
            }
            if at == ADC + 0x48 {
                return 2048;
            }
            *self.regs.get(&at).unwrap_or(&0)
        }
        fn write(&mut self, at: usize, value: u32) {
            self.regs.insert(at, value);
        }
        fn pmu(&mut self, reg: u8, value: Option<u32>) -> Option<u32> {
            let i = usize::from(reg - 0xee);
            if let Some(v) = value {
                if i == 1 && v & 2 == 0 {
                    self.restored = true;
                    if self.fail_restore {
                        return None;
                    }
                }
                self.power[i] = v;
            }
            Some(self.power[i])
        }
        fn settle(&mut self) {}
    }

    #[test]
    fn conversion_returns_one_fresh_sample_and_releases_analog_power() {
        let mut bus = Model {
            completion: true,
            power: [0x10, 0x40],
            ..Model::default()
        };
        assert_eq!(sample(&mut bus, 4), Ok(2048));
        assert_eq!(bus.power, [0x10, 0x40]);
        assert_eq!(bus.read(SYS + 0x24), 0);
        assert_eq!(bus.read(ASP + 4), 0);
    }

    #[test]
    fn external_pc1_uses_mux_19_without_powering_the_internal_battery_divider() {
        let mut bus = Model {
            completion: true,
            external: true,
            power: [0x10, 0x40],
            ..Model::default()
        };
        bus.regs.insert(ASP + 0x28, 0xc000);
        assert_eq!(sample_input(&mut bus, 4, Input::Pc1), Ok(2048));
        assert_eq!(bus.power, [0x10, 0x40]);
        assert_eq!(bus.read(ASP + 0x28), 0xc000);
        assert_eq!(bus.read(ASP + 4), 0);
    }

    #[test]
    fn timed_out_conversion_restores_power_and_can_be_retried() {
        let mut bus = Model::default();
        assert_eq!(sample(&mut bus, 4), Err(Error::Timeout));
        assert!(bus.restored);
        assert_eq!(bus.power, [0, 0]);
        bus.completion = true;
        assert_eq!(sample(&mut bus, 4), Ok(2048));
    }

    #[test]
    fn uncertain_power_restoration_overrides_the_sample_result() {
        let mut bus = Model {
            completion: true,
            fail_restore: true,
            ..Default::default()
        };
        assert_eq!(sample(&mut bus, 4), Err(Error::Restore));
    }

    #[test]
    fn pending_samples_from_a_stopped_session_survive_the_probe() {
        let mut bus = Model::default();
        bus.regs.insert(ADC + 0x54, 3);
        assert_eq!(sample(&mut bus, 8), Err(Error::Busy));
        assert!(!bus.regs.contains_key(&ADC));
        assert!(!bus.restored);
    }

    #[test]
    fn active_queue_is_left_running() {
        let mut bus = Model::default();
        bus.regs.insert(ADC, 2);
        assert_eq!(sample(&mut bus, 4), Err(Error::Busy));
        assert_eq!(bus.read(ADC), 2);
        assert!(!bus.restored);
    }
}
