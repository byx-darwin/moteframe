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

#[test]
fn channel_limits_include_framing_and_never_advance_on_overflow() {
    use moteframe_wearable_protocol::Frame;
    assert_eq!(Frame::new(2, 5, &[0; 17]).unwrap().as_bytes().len(), 20);
    assert_eq!(Frame::new(2, 5, &[0; 18]), Err(Status::Format));
    for limit in [20_u16, 21, 100, 243, 244, 512] {
        let max = usize::from(limit.min(244));
        let mut value = [0; 245];
        value[0] = 2;
        assert!(matches!(OtaFrame::parse(&value[..max],limit),
            Ok(OtaFrame::Data {bytes,offset:0}) if bytes.len() == max - 5));
        assert!(matches!(
            OtaFrame::parse(&value[..=max], limit),
            Err(Status::Format)
        ));
        let mut stream = RawStream::default();
        stream.set_enabled(true, true, true).unwrap();
        let samples = [RawSample {
            contact: true,
            pulse: 60,
            amplitude: 1,
        }; 48];
        let count = (max - 6) / 5;
        assert_eq!(
            stream.send(true, limit, &samples[..=count], |_| panic!(
                "overflow queued"
            )),
            Err(Status::Format)
        );
        stream
            .send(true, limit, &samples[..count], |v| {
                assert_eq!(v.len(), 6 + 5 * count);
                assert_eq!(&v[2..4], &[0, 0]);
                assert_eq!(usize::from(v[4]), count);
                Ok(())
            })
            .unwrap();
    }
    assert!(matches!(
        OtaFrame::parse(&[2, 255, 255, 255, 255, 0], 20),
        Err(Status::Format)
    ));
}

#[test]
fn raw_sequence_wraps_by_accepted_samples_only() {
    let mut stream = RawStream::default();
    stream.set_enabled(true, true, true).unwrap();
    let sample = RawSample {
        contact: true,
        pulse: 72,
        amplitude: 1,
    };
    // Reach 65535 through the public encoder, with no test-only state setter.
    for _ in 0..(u16::MAX / 15) {
        stream.send(true, 244, &[sample; 15], |_| Ok(())).unwrap();
    }
    for accepted in [false, true] {
        let result = stream.send(true, 20, &[sample; 2], |frame| {
            assert_eq!(&frame[2..5], &[255, 255, 2]);
            accepted.then_some(()).ok_or(Status::Unavailable)
        });
        assert_eq!(result, accepted.then_some(()).ok_or(Status::Unavailable));
    }
    stream
        .send(true, 20, &[sample], |frame| {
            assert_eq!(&frame[2..5], &[1, 0, 1]);
            Ok(())
        })
        .unwrap();
}
