// FR802x reference manual v1.5 §§3.4.15–16. The CPU must use the
// undivided 24 MHz branch (no LRC, 8 MHz substitution or PLL).
pub(crate) fn supports_24_mhz(soc_clk_sel: u32, soc_clk_div: u32) -> bool {
    soc_clk_sel & (0b111 | (1 << 6) | (1 << 11)) == 0 && soc_clk_div & 0xf == 0
}

// Require both peripheral bridges at divide-by-one before enabling the two
// masters. Other APB divisors remain usable by the SRAM-only heartbeat.
#[cfg(any(feature = "i2c", test))]
pub(crate) fn supports_i2c_24_mhz(sel: u32, div: u32) -> bool {
    supports_24_mhz(sel, div) && div & 0xf00 == 0
}

#[cfg(test)]
mod tests {
    use super::supports_24_mhz;

    #[test]
    fn accepts_nominal_24_mhz_and_ignores_unrelated_selectors() {
        assert!(supports_24_mhz(0, 0));
        assert!(supports_24_mhz(1 << 8, 3 << 10));
    }

    #[test]
    fn both_peripheral_bridges_must_use_divide_by_one_to_arm_buses() {
        assert!(super::supports_i2c_24_mhz(0, 0));
        assert!(!super::supports_i2c_24_mhz(1, 0));
        for divider in [1, 2, 3] {
            assert!(!super::supports_i2c_24_mhz(0, divider << 8));
            assert!(!super::supports_i2c_24_mhz(0, divider << 10));
        }
    }

    #[test]
    fn rejects_clock_mux_and_divider_changes() {
        for bit in [0, 1, 2, 6, 11] {
            assert!(!supports_24_mhz(1 << bit, 0));
        }
        for bit in 0..4 {
            assert!(!supports_24_mhz(0, 1 << bit));
        }
    }
}
