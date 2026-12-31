//! ADC0 battery input and opt-in external loans. VBAT never remaps JTAG.
#[cfg(feature = "external-adc")]
pub mod external;

use super::{Error, Register as R, Registers, reg, update};
const CONTROL: R = reg(0x4001_4000);
const STATUS: R = reg(0x4001_4004);
const FIFO: R = reg(0x4001_4008);
const DATA: R = reg(0x4001_400c);
const REF: R = reg(0x4001_4018);
const GATE: u32 = 1 << 30;
const STOP: u32 = 1 << 8;
const SAMPLE: u32 = 1 << 6;
const MODE: u32 = 6 | (3 << 3);

/// Single bounded sample of `CHARGE_VBAT`, 125K setting, in corrected 10-bit codes.
/// Requires exclusive ADC0 ownership and readable factory trim bytes.
/// # Errors
/// Reject invalid budget, failed readback, overflow or missing completion.
/// All returning paths after start request a stop and verify its readback.
pub fn sample_vbat(io: &mut impl Registers, budget: u32) -> Result<u16, Error> {
    sample_vbat_tracked(io, budget, || {})
}

/// Report an unconfirmed stop separately without overwriting a sampling fault.
/// # Errors
/// Same as [`sample_vbat`]. The callback is diagnostic only.
pub fn sample_vbat_tracked(
    io: &mut impl Registers,
    budget: u32,
    on_failure: impl FnOnce(),
) -> Result<u16, Error> {
    if budget == 0 {
        return Err(Error::InvalidConfig);
    }
    update(io, R::Gate, GATE, GATE)?;
    io.write(R::Reset, GATE);
    let (trim, offset) = calibration(io);
    update(io, REF, 63, trim)?;
    update(io, FIFO, 5, 0)?;
    update(io, CONTROL, 0x17f, STOP | MODE)?;
    if io.read(STATUS) & 3 != 0 {
        return Err(Error::Transfer);
    }
    let base = io.read(CONTROL);
    io.write(CONTROL, base | SAMPLE);
    io.write(CONTROL, (base | SAMPLE) & !STOP);
    let result = read_sample(io, budget, offset, MODE);
    io.write(CONTROL, base);
    let stopped = io.read(CONTROL) & (SAMPLE | STOP) == STOP;
    if !stopped {
        on_failure();
        return result.and(Err(Error::Readback));
    }
    result
}
fn calibration(io: &mut impl Registers) -> (u32, i16) {
    let trim = io.read(reg(0x4000_800b)) & 63;
    let offset = i16::from_le_bytes([
        io.read(reg(0x4000_800d)).to_le_bytes()[0],
        io.read(reg(0x4000_800e)).to_le_bytes()[0],
    ]);
    (trim, offset)
}

fn read_sample(io: &mut impl Registers, budget: u32, offset: i16, mode: u32) -> Result<u16, Error> {
    if io.read(CONTROL) & 0x17f != mode | SAMPLE {
        return Err(Error::Readback);
    }
    for _ in 0..budget {
        let status = io.read(STATUS);
        if status & 2 != 0 {
            return Err(Error::Transfer);
        }
        if status & 1 != 0 {
            let raw = io.read(DATA) & 1023;
            let corrected = i64::from(raw) - i64::from(offset);
            return u16::try_from(corrected.clamp(0, 1023)).map_err(|_| Error::Transfer);
        }
    }
    Err(Error::Timeout)
}

/// Confirm that the one-shot conversion stopped, including after a failed read.
pub fn stopped(io: &mut impl Registers) -> bool {
    io.read(R::Gate) & GATE != 0 && io.read(CONTROL) & (SAMPLE | STOP) == STOP
}
