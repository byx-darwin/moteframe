//! Public conversion contract for the 12-bit VBAT/4, IOLDO-referenced path.
#![cfg(feature = "battery")]

use core::num::NonZeroU16;
use fr8026d_chip::battery::millivolts;

#[test]
fn divides_by_the_adc_resolution_and_undoes_the_quarter_divider() {
    let reference = NonZeroU16::new(1800).unwrap();
    assert_eq!(millivolts(0, reference), Some(0));
    assert_eq!(millivolts(2048, reference), Some(3600));
    assert_eq!(millivolts(4095, reference), Some(7198));
    assert_eq!(millivolts(4096, reference), None);
}
