//! Encrypted-link software adapter with an explicit product capability set.
#![allow(
    clippy::unwrap_used,
    reason = "a rejected conformance vector must fail the test"
)]
use moteframe_wearable_protocol::{
    Frame, SoftwareAuth, Status,
    business::{BusinessBackend, DeviceRequest},
    client::{ControlClient, Incoming},
    endpoint::{Endpoint, Grant, Link, Product},
    history::HistoryBackend,
    installation_key,
    raw::RawSample,
};
#[derive(Default)]
struct Board {
    ends: u32,
    starts: u32,
    stops: u32,
    factory: bool,
    upgrade: bool,
}
impl BusinessBackend for Board {
    fn device(&mut self, r: DeviceRequest, o: &mut [u8; 16]) -> Result<usize, Status> {
        if r != DeviceRequest::Battery {
            return Err(Status::Unsupported);
        }
        o[..2].copy_from_slice(&[77, 1]);
        Ok(2)
    }
}
impl HistoryBackend for Board {}
impl Product for Board {
    fn discard_queued_data(&mut self, _: moteframe_wearable_protocol::endpoint::DataQueue) {}
    fn end_session(&mut self) {
        self.ends += 1;
    }
    fn permitted(&self, _: &[u8; 16], p: Grant) -> bool {
        match p {
            Grant::Factory => self.factory,
            Grant::Upgrade => self.upgrade,
        }
    }
    fn set_raw_sampling(&mut self, on: bool) -> Result<(), Status> {
        if on {
            self.starts += 1;
        } else {
            self.stops += 1;
        }
        Ok(())
    }
    fn stop_raw_sampling(&mut self) {
        self.stops += 1;
    }
}
#[test]
fn app_device_control_and_scoped_data() {
    let mut product = Board::default();
    let mut peripheral = Endpoint::new();
    let mut client = ControlClient::default();
    let device = [11; 6];
    let installation = [22; 16];
    let key = [33; 16];
    let cred = installation_key(&key, &device, &installation);
    let mut auth = SoftwareAuth::new(device, key, || Ok([44; 16]));
    let link = Link {
        encrypted: true,
        control_notify: true,
        data_notify: true,
        att_mtu: 247,
        value_limit: 244,
    };
    peripheral.update(&mut product, link);
    assert!(matches!(
        peripheral.ota(&product, &[3]),
        Err(Status::Unauthenticated)
    ));
    let mut exchange = |endpoint: &mut Endpoint, board: &mut Board, f: Frame| {
        let mut result = vec![];
        endpoint
            .control(board, &mut auth, 0, f.as_bytes(), |v| {
                result.extend(v);
                Ok(())
            })
            .unwrap();
        result
    };
    let challenge = exchange(
        &mut peripheral,
        &mut product,
        client.start(device, installation, 0).unwrap(),
    );
    let Some(Incoming::SendProof(proof)) = client.receive(&challenge, 0, &cred) else {
        panic!("missing proof")
    };
    let ok = exchange(&mut peripheral, &mut product, proof);
    assert!(matches!(
        client.receive(&ok, 0, &cred),
        Some(Incoming::Authenticated)
    ));
    let req = client.request(1, 2, &[], 0).unwrap();
    assert!(client.request(1, 2, &[], 0).is_err());
    peripheral
        .event(None, 1, 0x82, &[66, 0], |v| {
            assert!(matches!(
                client.receive(v, 1, &cred),
                Some(Incoming::Event(1, 0x82, [66, 0]))
            ));
            Ok(())
        })
        .unwrap();
    let bad = Frame::new(1, 2, &[0]).unwrap();
    assert!(client.receive(bad.as_bytes(), 2, &cred).is_none());
    let resp = exchange(&mut peripheral, &mut product, req);
    assert!(matches!(
        client.receive(&resp, 2, &cred),
        Some(Incoming::Reply(1, 2, [77, 1]))
    ));
    check_product_permissions(&mut peripheral, &mut product, &mut exchange);
    let manual = [1, 0, 0, 0, 1, 0, 0, 0, 0, 72, 0];
    assert_eq!(
        peripheral.event(None, 3, 0x81, &manual, |_| panic!("wrong owner")),
        Err(Status::Forbidden)
    );
    assert!(
        peripheral
            .event(Some(&installation), 3, 0x81, &manual, |_| Ok(()))
            .is_ok()
    );
    peripheral.update(
        &mut product,
        Link {
            encrypted: false,
            ..link
        },
    );
    assert_eq!(
        peripheral.event(None, 1, 0x82, &[66, 0], |_| panic!("guest")),
        Err(Status::Unauthenticated)
    );
    peripheral.update(&mut product, link);
    assert_eq!(
        exchange(
            &mut peripheral,
            &mut product,
            Frame::new(1, 2, &[]).unwrap()
        )[2],
        1
    );
    client.request(1, 2, &[], 10).unwrap();
    assert!(!client.timed_out(5009));
    assert!(client.timed_out(5010));
    assert!(client.start(device, installation, 5011).is_err());
    client.disconnected();
    assert!(client.start(device, installation, 5012).is_ok());
}

fn check_product_permissions(
    peripheral: &mut Endpoint,
    product: &mut Board,
    exchange: &mut impl FnMut(&mut Endpoint, &mut Board, Frame) -> Vec<u8>,
) {
    assert!(matches!(
        peripheral.ota(product, &[3]),
        Err(Status::Forbidden)
    ));
    product.upgrade = true;
    assert!(peripheral.ota(product, &[3]).is_ok());
    let start = Frame::new(3, 8, &[1]).unwrap();
    assert_eq!(exchange(peripheral, product, start.clone())[2], 9);
    product.factory = true;
    assert_eq!(exchange(peripheral, product, start)[2], 0);
    assert_eq!(product.starts, 1);
    product.factory = false;
    let sample = RawSample {
        contact: false,
        pulse: 0,
        amplitude: 0,
    };
    assert_eq!(
        peripheral.raw_samples(product, &[sample], |_| panic!("revoked")),
        Err(Status::Forbidden)
    );
    assert_eq!(product.stops, 1);
}
