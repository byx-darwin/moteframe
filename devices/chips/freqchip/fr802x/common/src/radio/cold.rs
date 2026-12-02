//! Common single-reference SDK v0.3.6 modem and revision-specific baseband.
use super::{BASEBAND, PACKET_RAM, read8, read32, write8, write32};
use crate::radio::trim::RadioTrim;
const APB0_CLOCK: usize = 0xe005_3024;
const RADIO_CLOCK: usize = 0xe005_5000;
const MODEM: usize = 0x500a_0000;
const CALIBRATION_BANK: usize = MODEM + 0x1da;

fn wait_register(address: usize, mask: u32, value: u32) -> bool {
    (0..32_768).any(|_| read32(address) & mask == value)
}

pub(super) fn start<const CHECK_PA: bool>(trim: &RadioTrim, timing: u32) -> Result<(), u32> {
    if CHECK_PA {
        // Before the IP and PA are known, take ownership only of these bits.
        // A mismatch must not leave the RF block clocked.
        const APB0_BRIDGE: usize = 0xe005_300c;
        const CLOCKS: [(usize, u32); 5] = [
            (APB0_BRIDGE, 1 << 6),
            (APB0_CLOCK, 1 << 10),
            (RADIO_CLOCK, 0x000f_003f),
            (RADIO_CLOCK + 4, 1),
            (RADIO_CLOCK + 8, 0x183),
        ];
        let initial = CLOCKS.map(|(address, mask)| read32(address) & mask);
        // The modem gate is downstream of the system APB0 bridge.
        update(APB0_BRIDGE, 1 << 6, 1 << 6);
        let ready = enable_clocks().and_then(|()| {
            // SDK v0.3.6 uses bit 7 to distinguish the alternate CMOS PA.
            if read8(MODEM + 0x5f) & 0x80 == 0 {
                Ok(())
            } else {
                Err(17)
            }
        });
        if let Err(code) = ready {
            for ((address, mask), value) in CLOCKS.into_iter().zip(initial).rev() {
                update(address, mask, value);
            }
            return Err(code);
        }
    } else {
        enable_clocks()?;
    }
    configure_modem(trim);
    configure_baseband(timing)
}

fn update(address: usize, mask: u32, value: u32) {
    write32(address, (read32(address) & !mask) | value);
}

fn update8(address: usize, mask: u8, value: u8) {
    write8(address, (read8(address) & !mask) | value);
}

#[inline(always)]
#[allow(clippy::inline_always)]
fn enable_clocks() -> Result<(), u32> {
    // Boot ROM leaves the MCU on 24 MHz. Select that clock for the
    // baseband and divide by two, then expose the modem and exchange RAM.
    if read32(0xe005_3004) & 3 != 0 {
        return Err(14);
    }
    let modem_apb = 1 << 10;
    update(APB0_CLOCK, modem_apb, modem_apb);
    update(RADIO_CLOCK, 0x000f_003f, 0x0001_000c);
    update(RADIO_CLOCK + 4, 1, 1);
    update(RADIO_CLOCK + 8, 0x183, 0x183);
    if !wait_register(BASEBAND + 4, u32::MAX, 0x1949_1001) {
        return Err(14);
    }
    Ok(())
}

#[inline(always)]
#[allow(clippy::inline_always)]
fn configure_modem(trim: &RadioTrim) {
    // SDK v0.3.6 single-reference v2 profile, also exercised on the FR8029D EVB.
    // Store byte-register offsets in 16 bits; widen only for the MMIO address.
    const BYTE_WRITES: &[(u16, u8)] = &[
        (0x07, 0x0f),
        (0x0a, 0x07),
        (0x0c, 0x07),
        (0x0f, 0x3f),
        (0x14, 0x3f),
        (0x3b, 0x01),
        (0x3e, 0xa0),
        (0x4f, 0x7f),
        (0x50, 0x74),
        (0xc3, 0x00),
        (0xc4, 0x02),
        (0xe0, 0x50),
        (0x192, 0x11),
        (0x193, 0x01),
        (0x2f4, 0x69),
        (0x19f, 0x11),
        (0x277, 0x00),
        (0x278, 0x00),
        (0x296, 0x04),
    ];
    for &(offset, value) in BYTE_WRITES {
        write8(MODEM + usize::from(offset), value);
    }
    for &(offset, value) in &[
        (0x40, 0x8faa_9800),
        (0x44, 0x203b_0884),
        (0x48, 0x8f11_0377),
        (0x6c, 0x107f_220f),
        (0x70, 0x8080_204e),
        (0x74, 0x0e30_27e0),
        (0xcc, 0x1515_183c),
        (0xd0, 0x0600_1515),
        (0xd8, 0x110b_2f02),
        (0xdc, 0xc350_c342),
        // Analog/modem profile selected by factory trim version 2.
        (0x100, 0xbacd_cf40),
        (0x104, 0xa651_0011),
        (0x108, 0xdeff_ffb7),
        (0x10c, 0x0000_0ddd),
        (0x110, 0x3939_3737),
        (0x178, 0x5a5a_5a3c),
        (0x194, 0x2554_8e01),
        (0x198, 0x0002_10a8),
        (0x2f0, 0x6903_0708),
    ] {
        write32(MODEM + offset, value);
    }

    update8(MODEM + 0x16, 0xf0, trim.synthesizer_trim << 4);
    update8(MODEM + 0x18, 0xf0, trim.synthesizer_trim & 0xf0);
    write8(MODEM + 0x62, trim.rx_bias_trim);

    // Set the gains and load the per-unit RX and TX tables before enabling events.
    update8(CALIBRATION_BANK, 0x10, 0x10);
    update8(MODEM + 0x19c, 0x77, trim.tx_kvco_fields());

    for (index, (scale_1m, scale_2m)) in trim.tx_modulation_bands().enumerate() {
        write8(MODEM + 0x1a0 + index, trim.tx_modulation_current);
        write8(MODEM + 0x1a8 + index, trim.tx_modulation_current);
        let offset = index * 2;
        for (bank, scale) in [(0x1b0, scale_1m), (0x1c0, scale_2m)] {
            let bytes = scale.to_le_bytes();
            write8(MODEM + bank + offset, bytes[0]);
            write8(MODEM + bank + offset + 1, bytes[1]);
        }
    }
    update8(CALIBRATION_BANK, 0x10, 0);
    for (index, &dc) in trim.rx_dc.iter().enumerate() {
        write8(MODEM + 0x247 + index, dc);
    }
    update8(MODEM + 0x275, 0x80, 0x80);
    update8(MODEM + 4, 1, 1);

    update8(CALIBRATION_BANK, 0x10, 0x10);

    for (index, &step) in trim.tx_power_steps.iter().enumerate() {
        let offset = MODEM + 0x33c + 12 * index;
        let tx = u32::from_le_bytes([
            0xe0 | step,
            0x83 | (step << 2),
            0x0f | (step << 4),
            0x3e | (step >> 4),
        ]);
        write32(offset, tx);
        write32(offset + 4, tx);
        write32(offset + 8, (tx & 0xffff) | 0x000f_0000);
    }
    update8(MODEM + 0x22b, 0x20, 0);
    update(APB0_CLOCK, 1 << 10, 0);
}

#[inline(never)]
pub(super) fn configure_baseband(event_timing: u32) -> Result<(), u32> {
    const BASEBAND_RESET: u32 = 1 << 31;
    write32(BASEBAND, BASEBAND_RESET);
    if !wait_register(BASEBAND, BASEBAND_RESET, 0) {
        return Err(16);
    }
    write32(BASEBAND, 0x0010_0607);
    // Clear volatile exchange memory before the event scheduler can own it.
    for address in (PACKET_RAM..PACKET_RAM + 0x4000).step_by(4) {
        write32(address, 0);
    }
    // The controller's RF table is indexed by ascending center frequency.
    for channel in 0_u8..40 {
        write8(PACKET_RAM + 0x100 + usize::from(channel), 2 * channel);
    }
    // BLE 1M timing and the PHY interface. The free-running slot clock,
    // submit port, status and RX queue pointers are intentionally excluded.
    for &(offset, value) in &[
        (0x074, 0x0000_1020),
        (0x078, 0xc8c0_0040),
        (0x07c, 0xe442_e402),
        (0x080, 0x0060_0a60),
        (0x084, 0x0060_0a60),
        (0x088, 0x0060_0a60),
        (0x08c, 0x0000_0a4a),
        (0x090, 0x0005_0702),
        (0x094, 0x0005_0601),
        (0x098, 0x0e50_2e02),
        (0x09c, 0x0e08_0002),
        (0x130, 0xff96_02d9),
        (0x134, 0x0001_0001),
        (0x140, 0x0016_02a4),
        (0x144, 0x0000_02a4),
        (0x148, 0x10),
        (0x150, 0x13),
        (0x15c, 0x3489_adef),
        (0x160, 0x3489_afdc),
        (0x164, 0x3000_0277),
        (0x170, 0x0003_02e6),
        (0x174, 0x0302),
        (0x178, 0x0016_52fc),
        (0x17c, 0x0037_ffcb),
        (0x198, 0x0c),
        (0x1c4, 0x003f_177e),
    ] {
        write32(BASEBAND + offset, value);
    }
    // Per-board event timing must be installed before the first event.
    write32(BASEBAND + 0xe0, event_timing);
    write32(BASEBAND + 0x20, 0x8000);
    write32(BASEBAND + 0x18, 0x8000);
    write32(BASEBAND + 0x0c, 0x0001_007e);
    write32(BASEBAND, 0x0010_0707);
    Ok(())
}
