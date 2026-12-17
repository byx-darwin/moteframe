//! Published rev2 interoperability and connection isolation vectors.
#![allow(
    clippy::unwrap_used,
    reason = "a rejected conformance vector must fail the test"
)]
use moteframe_wearable_protocol::{
    Authenticator, Frame, Session, SoftwareAuth, Status,
    client::{ControlClient, Incoming},
    crc8, installation_key,
};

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

// Fixed wire bytes including CRC, independent of the implementation under test.
// Each pair is one basic command and a matching successful response.
const BASIC: [(&str, &str); 33] = [
    ("010112", "0101000102030405123456789abc26"),
    ("01021b", "010200500042"),
    ("010301020304e0014d", "01030001020304e00174"),
    ("010409", "0104000102030401c6"),
    ("02012d", "0201000102030405060708090ad6"),
    ("0202010110270000e6", "0202000110270000cf"),
    ("020301038d", "0203000103e2"),
    ("020436", "0204000203bf"),
    ("020531", "0205000102030405060708090a0b0c0d0e0f1099"),
    ("0301010101000000b7", "0301000100000059"),
    ("0302058c", "03020005010203044652"),
    ("030336", "03030001018e"),
    ("0304000196", "030400010105000a00140058"),
    ("030500fc", "0305000108010000000000000000cd"),
    ("03062d", "0306000100000002000000011f"),
    ("03070100000002000000ef", "0307000102030405060708090a8b"),
    ("03080112", "03080015"),
    (
        "04010100000000000000006d",
        "040100070000000300000002000000b2",
    ),
    ("040200000000030000006f", "04020001000000060092"),
    ("040301000000000003", "04030094"),
    ("04040000000003000000f4bf", "0404000203000000c7"),
    ("0501000122", "0501000101e001ba"),
    ("050200ea", "050200010f00010002000000000000000063"),
    ("050300ff", "050300010100020067"),
    ("05040101f7", "05040001e2"),
    ("05050186", "0505000189"),
    ("0506010026", "050600be"),
    ("050700ab", "050700011400cc"),
    ("050879", "0508000403"),
    ("0510010001e6", "05100097"),
    ("05110100040a0000004142434445464748494a79", "0511000a001e"),
    ("051201002f", "051200bd"),
    ("0513010751", "0513000744"),
];
fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn no_dispatch(_: &[u8; 16], _: u8, _: u8, _: &[u8], _: &mut [u8; 16]) -> Result<usize, Status> {
    panic!("invalid or authentication frame reached the business backend")
}

fn check_device(device: &mut Session, auth: &mut impl Authenticator, tx: &[u8], rx: &[u8]) {
    let (g, c, p) = Frame::decode(tx).unwrap();
    let mut bad_request = tx.to_vec();
    *bad_request.last_mut().unwrap() ^= 1;
    assert!(device.control(3, &bad_request, auth, no_dispatch).is_none());
    // Supply only the business data. Session must encode status, opcode and CRC itself.
    let data = &rx[3..rx.len() - 1];
    let actual = device
        .control(3, tx, auth, |identity, group, command, params, out| {
            assert_eq!(*identity, seq(0x10));
            assert_eq!((group, command, params), (g, c, p));
            out[..data.len()].copy_from_slice(data);
            Ok(data.len())
        })
        .unwrap();
    assert_eq!(actual.as_bytes(), rx);
}

#[test]
fn basic_command_vectors_reject_corruption_and_consume_each_reply_once() {
    let mut app = ControlClient::default();
    let key = installation_key(&seq(0), &D, &seq(0x10));
    let hello = app.start(D, seq(0x10), 0).unwrap();
    assert_eq!(
        hello.as_bytes(),
        bytes("0001101112131415161718191a1b1c1d1e1f8a")
    );
    let challenge = bytes("000100202122232425262728292a2b2c2d2e2fe6");
    let mut device = Session::new();
    device.set_link(true, true);
    let mut auth = SoftwareAuth::new(D, seq(0), || Ok(seq(0x20)));
    assert_eq!(
        device
            .control(0, hello.as_bytes(), &mut auth, no_dispatch)
            .unwrap()
            .as_bytes(),
        challenge
    );
    let Some(Incoming::SendProof(proof)) = app.receive(&challenge, 1, &key) else {
        panic!("missing proof");
    };
    assert_eq!(
        proof.as_bytes(),
        bytes("0002d0a2e83e971daf9aa5785cf15f1aff1a05")
    );
    let accepted = device
        .control(1, proof.as_bytes(), &mut auth, no_dispatch)
        .unwrap();
    assert_eq!(accepted.as_bytes(), &[0, 2, 0, 0x2a]);
    assert!(matches!(
        app.receive(accepted.as_bytes(), 2, &key),
        Some(Incoming::Authenticated)
    ));
    let oversized = request(1, 2, &[0; 18]);
    let rejected = device
        .control(2, &oversized, &mut auth, no_dispatch)
        .unwrap();
    assert_eq!(
        Frame::decode(rejected.as_bytes()),
        Some((1, 2, &[Status::Format as u8][..]))
    );
    for (tx, rx) in BASIC {
        let (tx, rx) = (bytes(tx), bytes(rx));
        let (g, c, p) = Frame::decode(&tx).unwrap();
        assert_eq!(app.request(g, c, p, 3).unwrap().as_bytes(), tx);
        check_device(&mut device, &mut auth, &tx, &rx);
        // A valid CRC cannot make a malformed length or battery level acceptable.
        if (g, c) == (1, 2) {
            for payload in [&[0, 80][..], &[0, 101, 0], &[0, 80, 0, 0]] {
                assert!(app.receive(&request(g, c, payload), 4, &key).is_none());
            }
        }
        let mut corrupt = rx.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(app.receive(&corrupt, 4, &key).is_none());
        assert!(
            matches!(app.receive(&rx, 5, &key),
            Some(Incoming::Reply(group, command, data))
            if (group, command, data) == (g, c, &rx[3..rx.len() - 1])),
            "command {g:02x}/{c:02x}"
        );
        assert!(app.receive(&rx, 6, &key).is_none());
    }
    let battery = [1, 2, 0, 80, 0, 0x42];
    app.request(1, 2, &[], 7).unwrap();
    assert!(app.receive(&battery, 5007, &key).is_none());
    assert_eq!(app.start(D, seq(0x10), 5008), Err(Status::Conflict));
    app.disconnected();
    app.start(D, seq(0x10), 5009).unwrap();
    assert!(app.receive(&battery, 5010, &key).is_none());
    assert!(matches!(
        app.receive(&challenge, 5011, &key),
        Some(Incoming::SendProof(_))
    ));
}

#[test]
fn wrap_expires_control_wait_and_challenge_without_accepting_a_late_proof() {
    let mut client = ControlClient::default();
    client.start(D, seq(0x10), u64::MAX - 4999).unwrap();
    assert!(!client.timed_out(u64::MAX));
    assert!(client.timed_out(0));
    assert_eq!(client.start(D, seq(0x10), 1), Err(Status::Conflict));
    client.disconnected();
    client.start(D, seq(0x10), 2).unwrap();

    for (issued, received, expected) in [
        (u64::MAX - 9999, u64::MAX, 0),
        (u64::MAX - 10_000, u64::MAX, Status::AuthFailed as u8),
        (u64::MAX, 0, Status::AuthFailed as u8),
    ] {
        let mut device = Session::new();
        let mut auth = SoftwareAuth::new(D, seq(0), || Ok(seq(0x20)));
        device.set_link(true, true);
        let challenge = device
            .control(issued, &request(0, 1, &seq(0x10)), &mut auth, no_dispatch)
            .unwrap();
        assert_eq!(challenge.as_bytes()[2], 0);
        let reply = device
            .control(received, &request(0, 2, &PROOF), &mut auth, no_dispatch)
            .unwrap();
        assert_eq!(reply.as_bytes(), request(0, 2, &[expected]));
    }
}
