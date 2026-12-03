//! Characteristic-specific delivery across query replacement, revocation and reconnect.
use moteframe_wearable_protocol::{
    Frame, SoftwareAuth, Status,
    business::BusinessBackend,
    client::{ControlClient, Incoming},
    device_proof,
    endpoint::{DataQueue, Endpoint, Grant, Link, Product},
    history::{HistoryBackend, HistoryKind, HistoryQuery, HistoryRecord, HistorySnapshot},
    installation_key,
    raw::RawSample,
};
#[derive(Default)]
struct Adapter {
    expired: bool,
    busy: bool,
    dropped: Vec<DataQueue>,
}
impl BusinessBackend for Adapter {}
impl Product for Adapter {
    fn end_session(&mut self) {}
    fn permitted(&self, _: &[u8; 16], p: Grant) -> bool {
        p == Grant::Factory
    }
    fn set_raw_sampling(&mut self, _: bool) -> Result<(), Status> {
        Ok(())
    }
    fn stop_raw_sampling(&mut self) {}
    fn discard_queued_data(&mut self, queue: DataQueue) {
        self.dropped.push(queue);
    }
}
impl HistoryBackend for Adapter {
    fn open(&mut self, _: HistoryQuery) -> Result<HistorySnapshot, Status> {
        if self.busy {
            return Err(Status::Unavailable);
        }
        Ok(HistorySnapshot {
            generation: 9,
            high: 1,
            count: 1,
        })
    }
    fn next(
        &mut self,
        _: HistoryQuery,
        _: u32,
        after: u32,
        _: u32,
    ) -> Result<Option<HistoryRecord>, Status> {
        if self.expired {
            return Err(Status::Expired);
        }
        if after == 0 {
            return HistoryRecord::new(1, HistoryKind::HeartRate, &[11, 0, 0, 0, 72, 0]).map(Some);
        }
        Ok(None)
    }
}
fn write(
    ep: &mut Endpoint,
    adapter: &mut Adapter,
    auth: &mut impl moteframe_wearable_protocol::Authenticator,
    frame: &Frame,
) -> Result<Vec<u8>, Status> {
    let mut reply = Vec::new();
    ep.control(adapter, auth, 1, frame.as_bytes(), |v| {
        reply.extend_from_slice(v);
        Ok(())
    })?;
    Ok(reply)
}
fn active(
    ep: &mut Endpoint,
    board: &mut Adapter,
    auth: &mut impl moteframe_wearable_protocol::Authenticator,
) -> Result<(), Status> {
    ep.update(
        board,
        Link {
            encrypted: true,
            control_notify: true,
            data_notify: true,
            att_mtu: 247,
            value_limit: 244,
        },
    );
    write(ep, board, auth, &Frame::new(0, 1, &[1; 16])?)?;
    let proof = device_proof(
        &installation_key(&[3; 16], &[2; 6], &[1; 16]),
        &[2; 6],
        &[1; 16],
        &[4; 16],
    );
    assert_eq!(write(ep, board, auth, &Frame::new(0, 2, &proof)?)?[2], 0);
    Ok(())
}
#[test]
fn failed_open_preserves_queued_window_and_expiry_purges_only_history() -> Result<(), Status> {
    let mut ep = Endpoint::new();
    let mut board = Adapter::default();
    let mut auth = SoftwareAuth::new([2; 6], [3; 16], || Ok([4; 16]));
    active(&mut ep, &mut board, &mut auth)?;
    let open = Frame::new(4, 1, &[1, 0, 0, 0, 0, 0, 0, 0, 0])?;
    assert_eq!(write(&mut ep, &mut board, &mut auth, &open)?[2], 0);
    assert_eq!(
        write(
            &mut ep,
            &mut board,
            &mut auth,
            &Frame::new(4, 2, &[0, 0, 0, 0, 1, 0, 0, 0])?
        )?[2],
        0
    );
    let read = Frame::new(4, 3, &[1, 0, 0, 0, 0, 0])?;
    assert_eq!(write(&mut ep, &mut board, &mut auth, &read)?[2], 0);
    board.dropped.clear();
    board.busy = true;
    assert_eq!(
        write(&mut ep, &mut board, &mut auth, &open)?[2],
        Status::Unavailable as u8
    );
    assert_eq!(board.dropped.len(), 0);
    board.busy = false;
    assert!(ep.next_history(&mut board, |v| {
        assert_eq!(v[..2], [4, 0x81]);
        Ok(())
    })?);
    assert_eq!(write(&mut ep, &mut board, &mut auth, &read)?[2], 0);
    board.dropped.clear();
    board.expired = true;
    assert_eq!(
        ep.next_history(&mut board, |_| panic!("expired notification")),
        Err(Status::Expired)
    );
    assert_eq!(&board.dropped, &[DataQueue::History]);
    assert_eq!(
        write(&mut ep, &mut board, &mut auth, &read)?[2],
        Status::Expired as u8
    );
    assert_eq!(board.dropped.len(), 2);
    Ok(())
}
#[test]
fn raw_244_is_accepted_only_after_subscribed_start() -> Result<(), Status> {
    let mut board = Adapter::default();
    let mut ep = Endpoint::new();
    let mut auth = SoftwareAuth::new([2; 6], [3; 16], || Ok([4; 16]));
    ep.update(
        &mut board,
        Link {
            encrypted: true,
            control_notify: true,
            data_notify: true,
            att_mtu: 247,
            value_limit: 244,
        },
    );
    let mut app = ControlClient::default();
    let key = installation_key(&[3; 16], &[2; 6], &[1; 16]);
    let req = app.start([2; 6], [1; 16], 0)?;
    let challenge = write(&mut ep, &mut board, &mut auth, &req)?;
    let Some(Incoming::SendProof(proof)) = app.receive(&challenge, 1, &key) else {
        return Err(Status::AuthFailed);
    };
    let ack = write(&mut ep, &mut board, &mut auth, &proof)?;
    assert!(matches!(
        app.receive(&ack, 2, &key),
        Some(Incoming::Authenticated)
    ));
    let start = app.request(3, 8, &[1], 2)?;
    let ok = write(&mut ep, &mut board, &mut auth, &start)?;
    assert!(matches!(
        app.receive(&ok, 3, &key),
        Some(Incoming::Reply(3, 8, []))
    ));
    let mut value = Vec::new();
    ep.raw_samples(
        &mut board,
        &[RawSample {
            contact: true,
            pulse: 70,
            amplitude: 80,
        }; 47],
        |bytes| {
            value.extend_from_slice(bytes);
            Ok(())
        },
    )?;
    assert_eq!(value.len(), 241);
    assert!(app.receive(&value, 4, &key).is_none());
    assert_eq!(app.raw_data(true, 4, 244, &value)?.samples().len(), 47);
    assert!(matches!(
        app.raw_data(true, 4, 20, &value),
        Err(Status::Format)
    ));
    assert!(matches!(
        app.raw_data(false, 5, 244, &value),
        Err(Status::Forbidden)
    ));
    assert!(matches!(
        app.raw_data(true, 6, 244, &value),
        Err(Status::Forbidden)
    ));
    Ok(())
}
