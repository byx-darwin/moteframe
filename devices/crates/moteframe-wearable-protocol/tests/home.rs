//! Authenticated home status, canonical minimum-MTU values, routing and missing fields.
#![cfg(feature = "archive")]
use moteframe_wearable_protocol::archive::{
    Scope,
    home::{Gap, Select, Summary, Supply},
};
const S: Scope = Scope {
    device: [12; 6],
    generation: 17,
    binding: 9,
    recording: 4,
};
#[test]
fn selection_and_summary_keep_zero_samples_distinct_from_missing() {
    for select in [Select::Device, Select::Recording(S)] {
        assert_eq!(Select::parse(select.encode().as_slice()), Ok(select));
    }
    let mut invalid = Select::Recording(S).encode().as_slice().to_vec();
    invalid[15..19].fill(0);
    assert!(Select::parse(&invalid).is_err());
    let home = Summary {
        supply: Supply::ExternalIdle,
        selected: true,
        gaps: Some([None, Some(Gap::OpticsPaused), Some(Gap::Full)]),
        last_us: Some(0),
        pending: Some(0),
    };
    let value = home.encode();
    assert_eq!(value.as_slice().len(), 16);
    assert_eq!(Summary::parse(value.as_slice()), Ok(home));
    assert_eq!(value.as_slice()[3], 24);
    let idle = Summary {
        supply: Supply::Unknown,
        selected: false,
        gaps: None,
        last_us: None,
        pending: None,
    };
    assert_eq!(Summary::parse(idle.encode().as_slice()), Ok(idle));
    for index in [0, 1, 2, 3, 4, 12] {
        let mut raw = idle.encode().as_slice().to_vec();
        raw[index] = 255;
        assert!(Summary::parse(&raw).is_err());
    }
}
