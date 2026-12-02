//! FR802x true random number generator.

/// An unavailable generator, failed on-chip health test, or missed ready signal.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Another caller owns the peripheral.
    Busy,
    /// The oscillator failed its on-chip statistical tests.
    Health,
    /// Register programming or collection did not complete in time.
    Timeout,
}

trait Registers {
    fn read(&mut self, offset: usize) -> u32;
    fn write(&mut self, offset: usize, value: u32);
}

// FR802x SDK 0.3.6, driver_trng.h and driver_trng.c. A full entropy block
// contains six independent 32-bit register reads after one ready indication.
const MASK: usize = 0x100;
const STATUS: usize = 0x104;
const CLEAR: usize = 0x108;
const OSCILLATOR: usize = 0x10c;
const DATA: usize = 0x114;
const ENABLE: usize = 0x12c;
const INTERVAL: usize = 0x130;
const AUTOCORR: usize = 0x134;
const RESET: usize = 0x140;
const AUTOCORR_ERROR: u32 = 1 << 1;
const HEALTH_ERRORS: u32 = 0x0e;
const POLLS: usize = 100_000;

fn reset_source(regs: &mut impl Registers) {
    regs.write(RESET, 1);
    regs.write(MASK, !0x0f);
}

fn clear_previous_sample(regs: &mut impl Registers) -> Result<(), Error> {
    regs.write(ENABLE, 0);
    regs.write(CLEAR, 0x0f);
    for _ in 0..POLLS {
        let flags = regs.read(STATUS) & 0x0f;
        if flags & AUTOCORR_ERROR != 0 {
            reset_source(regs);
            return Err(Error::Health);
        }
        if flags == 0 {
            return Ok(());
        }
    }
    Err(Error::Timeout)
}

fn collect(regs: &mut impl Registers, out: &mut [u8]) -> Result<(), Error> {
    clear_previous_sample(regs)?;
    regs.write(ENABLE, 1);
    for _ in 0..POLLS {
        let status = regs.read(STATUS);
        if status & HEALTH_ERRORS != 0 {
            reset_source(regs);
            return Err(Error::Health);
        }
        if status & 1 != 0 {
            // Read all six entropy registers in sequence, even when
            // the consumer only wants an 8-byte LE Rand result.
            for index in 0..6 {
                let bytes = regs.read(DATA + index * 4).to_le_bytes();
                if let Some(chunk) = out.get_mut(index * 4..) {
                    let len = chunk.len().min(4);
                    chunk[..len].copy_from_slice(&bytes[..len]);
                }
            }
            return Ok(());
        }
    }
    Err(Error::Timeout)
}

fn fill_from(regs: &mut impl Registers, out: &mut [u8]) -> Result<(), Error> {
    if out.is_empty() {
        return Ok(());
    }
    regs.write(ENABLE, 0);
    regs.write(MASK, !0x0f);
    let result = (|| {
        // A prior owner can leave AUTOCORR_ERR latched. ICR cannot clear it.
        // Reset before programming the first calibration candidate.
        if regs.read(STATUS) & AUTOCORR_ERROR != 0 {
            reset_source(regs);
            if !(0..POLLS).any(|_| regs.read(STATUS) & AUTOCORR_ERROR == 0) {
                return Err(Error::Health);
            }
        }
        // Bounded subset of the SDK oscillator/sample-count calibration.
        // Discard calibration samples; a failure during output collection
        // invalidates the entire result.
        let mut calibrated = false;
        'calibrate: for oscillator in 1..=3 {
            for interval in [200, 311, 422, 533] {
                regs.write(ENABLE, 0);
                regs.write(OSCILLATOR, oscillator);
                regs.write(INTERVAL, interval);
                if !(0..POLLS)
                    .any(|_| regs.read(OSCILLATOR) == oscillator && regs.read(INTERVAL) == interval)
                {
                    return Err(Error::Timeout);
                }
                regs.write(AUTOCORR, 0);
                match collect(regs, &mut []) {
                    Ok(()) => {
                        calibrated = true;
                        break 'calibrate;
                    }
                    Err(Error::Health) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        if !calibrated {
            return Err(Error::Health);
        }
        for chunk in out.chunks_mut(24) {
            collect(regs, chunk)?;
        }
        Ok(())
    })();
    regs.write(ENABLE, 0);
    regs.write(CLEAR, 0x0f);
    if result.is_err() {
        out.fill(0);
    }
    result
}

#[cfg(target_arch = "arm")]
struct Mmio;

#[cfg(target_arch = "arm")]
impl Registers for Mmio {
    fn read(&mut self, offset: usize) -> u32 {
        // SAFETY: Only documented aligned TRNG word offsets are passed in.
        unsafe { core::ptr::read_volatile((0xe00b_0000 + offset) as *const u32) }
    }
    fn write(&mut self, offset: usize, value: u32) {
        // SAFETY: Only documented aligned TRNG word offsets are passed in.
        unsafe { core::ptr::write_volatile((0xe00b_0000 + offset) as *mut u32, value) }
    }
}

/// Fill a buffer using the FR802x oscillator and its hardware health tests.
///
/// # Errors
/// Returns an error and zeroes the destination if the TRNG is busy, unhealthy,
/// or fails to signal valid data within a bounded number of status reads.
#[cfg(target_arch = "arm")]
pub fn fill(out: &mut [u8]) -> Result<(), Error> {
    use core::sync::atomic::{AtomicBool, Ordering};
    static OWNED: AtomicBool = AtomicBool::new(false);
    if OWNED
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        out.fill(0);
        return Err(Error::Busy);
    }
    critical_section::with(|_| {
        let epbclken = 0xe005_3014 as *mut u32;
        // SAFETY: FR802x EPBCLKEN is a 32-bit clock enable register. The
        // critical section protects its shared read-modify-write.
        unsafe { epbclken.write_volatile(epbclken.read_volatile() | (1 << 9)) };
    });
    let result = fill_from(&mut Mmio, out);
    OWNED.store(false, Ordering::Release);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silicon {
        batches: &'static [u32],
        resets: usize,
        stuck_after_reset: bool,
        mask: u32,
        n: usize,
        enabled: bool,
        status: u32,
        source: u32,
        interval: u32,
    }
    impl Silicon {
        fn new(batches: &'static [u32]) -> Self {
            Self {
                batches,
                resets: 0,
                stuck_after_reset: false,
                mask: 0xf,
                n: 0,
                enabled: false,
                status: 1,
                source: 0,
                interval: 0,
            }
        }
    }
    impl Registers for Silicon {
        fn read(&mut self, offset: usize) -> u32 {
            match offset {
                0x104 => self.status,
                0x10c => self.source,
                0x130 => self.interval,
                0x114..=0x128 => {
                    assert!(self.enabled && self.status == 1);
                    0x03020100
                        + 0x10101010 * (self.n as u32)
                        + 0x04040404 * ((offset - 0x114) as u32 / 4)
                }
                _ => 0,
            }
        }
        fn write(&mut self, offset: usize, value: u32) {
            match offset {
                0x100 => self.mask = value,
                // AUTOCORR_ERR survives an ICR write (reference manual §11.4.4).
                0x108 => self.status &= !(value & 0x0d),
                0x140 if value == 1 => {
                    self.resets += 1;
                    self.enabled = false;
                    self.status = if self.stuck_after_reset { 2 } else { 0 };
                    self.source = 0;
                    self.interval = 0;
                    self.mask = 0xf;
                }
                0x10c => self.source = value,
                0x130 => self.interval = value,
                0x12c => {
                    self.enabled = value != 0;
                    if self.enabled {
                        assert_eq!(self.status, 0, "old entropy data still valid");
                        assert_eq!(self.mask & 0xf, 0, "reset lost the interrupt mask setup");
                        assert_ne!(self.source, 0);
                        assert_ne!(self.interval, 0);
                        self.status = self.batches[self.n];
                        self.n += 1;
                    }
                }
                _ => {}
            }
        }
    }
    #[test]
    fn discards_calibration_and_takes_fresh_words_for_each_batch() {
        let mut regs = Silicon::new(&[1, 1, 1]);
        let mut out = [0; 26];
        assert_eq!(fill_from(&mut regs, &mut out), Ok(()));
        assert_eq!(&out[..4], &[0x20, 0x21, 0x22, 0x23]);
        assert_eq!(&out[24..], &[0x30, 0x31]);
        assert!(!regs.enabled);
    }
    #[test]
    fn health_failure_even_with_valid_flag_erases_partial_output() {
        for faults in [&[1, 1, 3][..], &[1, 1, 5], &[1, 1, 9]] {
            let mut regs = Silicon::new(faults);
            let mut out = [0xee; 25];
            assert_eq!(fill_from(&mut regs, &mut out), Err(Error::Health));
            assert_eq!(out, [0; 25]);
            assert!(!regs.enabled);
        }
    }
    #[test]
    fn inherited_autocorrelation_fault_is_reset_before_calibration_and_output() {
        let mut regs = Silicon::new(&[1, 1]);
        regs.status = 3; // A stale valid bit together with the sticky failure.
        let mut out = [0xee; 4];
        assert_eq!(fill_from(&mut regs, &mut out), Ok(()));
        assert_eq!((regs.resets, regs.n), (1, 2));
        assert_eq!(out, [0x20, 0x21, 0x22, 0x23]);
        assert!(!regs.enabled);
    }

    #[test]
    fn persistent_autocorrelation_fault_is_bounded_and_the_next_call_can_recover() {
        let mut regs = Silicon::new(&[1, 1]);
        regs.status = 2;
        regs.stuck_after_reset = true;
        let mut out = [0xee; 4];
        assert_eq!(fill_from(&mut regs, &mut out), Err(Error::Health));
        assert_eq!(out, [0; 4]);
        assert_eq!((regs.resets, regs.n), (1, 0));
        assert!(!regs.enabled);
        regs.stuck_after_reset = false;
        assert_eq!(fill_from(&mut regs, &mut out), Ok(()));
        assert_eq!(regs.resets, 2);
        assert_eq!(out, [0x20, 0x21, 0x22, 0x23]);
    }

    #[test]
    fn calibration_reapplies_configuration_after_a_health_reset() {
        let mut regs = Silicon::new(&[3, 1, 1]);
        let mut out = [0xee; 4];
        assert_eq!(fill_from(&mut regs, &mut out), Ok(()));
        assert_eq!(regs.resets, 1);
        assert_eq!(out, [0x30, 0x31, 0x32, 0x33]);
    }

    #[test]
    fn missing_ready_times_out_and_disables_the_source() {
        let mut regs = Silicon::new(&[1, 0]);
        let mut out = [0xee; 8];
        assert_eq!(fill_from(&mut regs, &mut out), Err(Error::Timeout));
        assert_eq!(out, [0; 8]);
        assert!(!regs.enabled);
    }
}
