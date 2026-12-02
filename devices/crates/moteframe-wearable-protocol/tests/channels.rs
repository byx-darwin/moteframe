//! Dedicated channel framing, capacity and authorization checks.
#![allow(
    clippy::unwrap_used,
    reason = "a rejected conformance vector must fail the test"
)]
use moteframe_wearable_protocol::{
    Status,
    ota::OtaFrame,
    raw::{RawSample, RawStream},
};
#[test]
fn ota_separate_framing_bounds() {
    assert!(matches!(
        OtaFrame::parse(&[1, 0x61, 0x16, 0, 0, 0x98, 0xda, 0x8b, 0xb9], 20),
        Ok(OtaFrame::Begin {
            length: 5729,
            crc32: 0xb98b_da98
        })
    ));
    assert!(OtaFrame::parse(&[3, 0], 20).is_err());
    assert!(OtaFrame::parse(&[2, 0, 0, 0, 0], 20).is_err());
    assert!(OtaFrame::parse(&[4, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0], 20).is_err());
    assert!(OtaFrame::parse(&[2; 244], 20).is_err());
    assert!(
        matches!(OtaFrame::parse(&[2;244],244),Ok(OtaFrame::Data{bytes,..}) if bytes.len()==239)
    );
}
#[test]
fn factory_gate_and_backpressure() {
    let mut r = RawStream::default();
    let s = RawSample {
        contact: true,
        pulse: 72,
        amplitude: 0x1234,
    };
    assert_eq!(r.set_enabled(true, false, true), Err(Status::Forbidden));
    assert_eq!(r.send(true, 20, &[s], |_| Ok(())), Err(Status::Forbidden));
    r.set_enabled(true, true, true).unwrap();
    assert_eq!(r.send(true, 20, &[s; 3], |_| Ok(())), Err(Status::Format));
    assert_eq!(
        r.send(true, 20, &[s], |_| Err(Status::Unavailable)),
        Err(Status::Unavailable)
    );
    r.send(true, 20, &[s], |v| {
        assert_eq!(&v[..10], &[3, 0x84, 0, 0, 1, 1, 72, 0, 0x34, 0x12]);
        Ok(())
    })
    .unwrap();
    r.send(true, 20, &[s], |v| {
        assert_eq!(&v[2..5], &[1, 0, 1]);
        Ok(())
    })
    .unwrap();
    assert_eq!(r.send(false, 20, &[s], |_| Ok(())), Err(Status::Forbidden));
    assert_eq!(r.send(true, 20, &[s], |_| Ok(())), Err(Status::Forbidden));
}
