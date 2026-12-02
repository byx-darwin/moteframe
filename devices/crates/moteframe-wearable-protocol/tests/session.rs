//! Published rev2 interoperability and connection isolation vectors.
#![allow(
    clippy::unwrap_used,
    reason = "a rejected conformance vector must fail the test"
)]
use moteframe_wearable_protocol::{Frame, Session, SoftwareAuth, Status, crc8, installation_key};

const D: [u8; 6] = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc];
const PROOF: [u8; 16] = [
    0xd0, 0xa2, 0xe8, 0x3e, 0x97, 0x1d, 0xaf, 0x9a, 0xa5, 0x78, 0x5c, 0xf1, 0x5f, 0x1a, 0xff, 0x1a,
];
fn seq(start: u8) -> [u8; 16] {
    core::array::from_fn(|i| start + u8::try_from(i).unwrap())
}
fn request(g: u8, c: u8, p: &[u8]) -> Vec<u8> {
    let mut v = vec![g, c];
    v.extend(p);
    v.push(crc8(&v));
    v
}
#[test]
fn published_exchange_and_reconnect() {
    assert_eq!(crc8(b"123456789"), 0xf4);
    assert_eq!(
        installation_key(&seq(0), &D, &seq(0x10)),
        [
            0xc0, 0xa8, 0x62, 0xef, 0xa1, 0x2e, 0xb1, 0x83, 0x01, 0x20, 0xca, 0x77, 0x40, 0x43,
            0xb6, 0x6d
        ]
    );
    let mut s = Session::new();
    let mut a = SoftwareAuth::new(D, seq(0), || Ok(seq(0x20)));
    let mut calls = 0;
    let mut send = |s: &mut Session, req: &[u8]| {
        s.control(0, req, &mut a, |i, g, c, p, out| {
            assert_eq!(*i, seq(0x10));
            assert_eq!((g, c, p), (1, 2, &[][..]));
            calls += 1;
            out[..2].copy_from_slice(&[80, 0]);
            Ok(2)
        })
    };
    assert!(send(&mut s, &request(0, 1, &seq(0x10))).is_none());
    s.set_link(true, true);
    assert_eq!(
        send(&mut s, &[1, 2, 0x1b]).as_ref().map(Frame::as_bytes),
        Some(&[1, 2, 1, 0x46][..])
    );
    let challenge = request(0, 1, &seq(0x10));
    assert_eq!(challenge.last(), Some(&0x8a));
    let mut reply = vec![0, 1, 0];
    reply.extend(seq(0x20));
    reply.push(0xe6);
    assert_eq!(send(&mut s, &challenge).unwrap().as_bytes(), &reply);
    assert_eq!(
        send(&mut s, &request(0, 2, &PROOF)).unwrap().as_bytes(),
        &[0, 2, 0, 0x2a]
    );
    assert_eq!(
        send(&mut s, &[1, 2, 0x1b]).unwrap().as_bytes(),
        &[1, 2, 0, 80, 0, 0x42]
    );
    s.disconnect();
    s.set_link(true, true);
    assert_eq!(
        send(&mut s, &request(0, 2, &PROOF)).unwrap().as_bytes(),
        &[0, 2, 2, 0x24]
    );
    assert_eq!(
        send(&mut s, &[1, 2, 0x1b]).unwrap().as_bytes(),
        &[1, 2, 1, 0x46]
    );
    assert_eq!(calls, 1);
}
#[test]
fn wrong_proof_consumed_expiry_and_corruption() {
    let mut s = Session::new();
    s.set_link(true, true);
    let mut a = SoftwareAuth::new(D, seq(0), || Ok(seq(0x20)));
    let mut send = |ms, req: &[u8]| {
        s.control(ms, req, &mut a, |_, _, _, _, _| Err(Status::Unsupported))
            .map(|f| f.as_bytes()[2])
    };
    assert_eq!(send(0, &[1, 2, 0]), None);
    assert_eq!(send(100, &request(0, 1, &seq(0x10))), Some(0));
    assert_eq!(send(101, &request(0, 2, &seq(0))), Some(2));
    assert_eq!(send(102, &request(0, 2, &PROOF)), Some(2));
    assert_eq!(send(1000, &request(0, 1, &seq(0x10))), Some(0));
    assert_eq!(send(11000, &request(0, 2, &PROOF)), Some(2));
    assert_eq!(send(20000, &request(0, 1, &seq(0x10))), Some(0));
    assert_eq!(send(29999, &request(0, 2, &PROOF)), Some(0));
}
