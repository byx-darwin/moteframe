//! Optional surface temperature records coexist with all original group-04 kinds.
#![cfg(feature = "skin-history")]
use moteframe_wearable_protocol::history::{
    HistoryKind, HistoryRecord,
    skin::{Context, Observation},
};

#[test]
fn signed_values_include_context_and_origin_and_reject_unusable_metadata() {
    let point = Observation {
        utc: 0x100,
        sixteenths_c: -47,
        context: Context::Charging,
        generation: 8,
        binding: 9,
        recording: 10,
    };
    let record = point.record(1).unwrap_or_else(|_| unreachable!());
    assert_eq!(
        record.content(),
        &[0, 1, 0, 0, 209, 255, 2, 8, 0, 0, 0, 9, 0, 0, 0, 10, 0, 0, 0]
    );
    assert_eq!(Observation::parse(record.content()), Ok(point));
    let mut damaged = point
        .record(1)
        .unwrap_or_else(|_| unreachable!())
        .content()
        .to_vec();
    for (index, value) in [(6, 0), (6, 3), (15, 0), (8, 1)] {
        damaged.copy_from_slice(record.content());
        damaged[index] = value;
        if index == 8 {
            damaged[..4].fill(0);
        }
        assert!(HistoryRecord::new(1, HistoryKind::SkinTemperature, &damaged).is_err());
    }
    assert_eq!(HistoryKind::try_from(11), Ok(HistoryKind::SkinTemperature));
}

#[test]
fn matched_control_reply_accepts_the_optional_history_kind() {
    let mut q = [0; 9];
    q[0] = 11;
    assert_eq!(
        moteframe_wearable_protocol::business::validate_reply(4, 1, &q, &[0; 12]),
        Ok(())
    );
}
