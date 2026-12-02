#![allow(clippy::unwrap_used)]
extern crate std;
use super::*;
use std::{vec, vec::Vec};

#[test]
fn content_lengths_match_each_fixed_wire_shape() {
    use HistoryKind::{
        Activity, BloodPressure, Daily, Glucose, HeartRate, Hrv, Oxygen, Sleep, Sport, Stress,
    };
    for (kind, bytes) in [
        (HeartRate, 6),
        (Glucose, 6),
        (BloodPressure, 10),
        (Oxygen, 8),
        (Stress, 5),
        (Hrv, 6),
        (Sleep, 9),
        (Sport, 19),
        (Activity, 14),
        (Daily, 14),
    ] {
        assert_eq!(kind.record_len(), bytes);
    }
}

struct Store {
    generation: u32,
    records: Vec<HistoryRecord>,
}
impl HistoryBackend for Store {
    fn open(&mut self, query: HistoryQuery) -> Result<HistorySnapshot, Status> {
        let mut high = 0;
        let mut count = 0;
        for record in self
            .records
            .iter()
            .filter(|record| record.kind == query.kind && query.contains(record.utc()))
        {
            count += 1;
            high = record.id;
        }
        Ok(HistorySnapshot {
            generation: self.generation,
            high,
            count,
        })
    }
    fn next(
        &mut self,
        query: HistoryQuery,
        generation: u32,
        after: u32,
        high: u32,
    ) -> Result<Option<HistoryRecord>, Status> {
        if self.generation != generation {
            return Err(Status::Expired);
        }
        Ok(self
            .records
            .iter()
            .find(|record| {
                record.kind == query.kind
                    && query.contains(record.utc())
                    && after < record.id
                    && record.id <= high
            })
            .copied())
    }
}
fn golden() -> Store {
    Store {
        generation: 1,
        records: vec![
            HistoryRecord::new(1, HistoryKind::HeartRate, &[0x00, 0xf1, 0x53, 0x65, 72, 0])
                .unwrap(),
            HistoryRecord::new(3, HistoryKind::HeartRate, &[0x01, 0xf1, 0x53, 0x65, 73, 0])
                .unwrap(),
        ],
    }
}
fn link(mtu: u16) -> HistoryLink {
    HistoryLink {
        authenticated: true,
        subscribed: true,
        att_mtu: mtu,
        implementation_limit: 244,
    }
}
fn cmd(
    session: &mut HistorySession,
    backend: &mut impl HistoryBackend,
    transport: HistoryLink,
    opcode: u8,
    args: &[u8],
) -> Result<Vec<u8>, Status> {
    let mut output = [0; 16];
    let len = session.handle(backend, transport, opcode, args, &mut output)?;
    Ok(output[..len].to_vec())
}
fn sent(
    session: &mut HistorySession,
    backend: &mut impl HistoryBackend,
    transport: HistoryLink,
) -> Result<Vec<u8>, Status> {
    let mut bytes = Vec::new();
    let did_send = session.send_next(backend, transport, |output| {
        bytes.extend_from_slice(output);
        Ok(())
    })?;
    assert_eq!(did_send, !bytes.is_empty());
    Ok(bytes)
}
const HEART_ALL: [u8; 9] = [1, 0, 0, 0, 0, 0, 0, 0, 0];
const BATCH: [u8; 9] = [0, 0, 0, 0, 3, 0, 0, 0, 244];

#[test]
fn batch_matches_published_ack_and_entire_event_then_eof() {
    let mut session = HistorySession::new();
    let mut backend = golden();
    let transport = link(247);
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap(),
        [1, 0, 0, 0, 3, 0, 0, 0, 2, 0, 0, 0]
    );
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap(),
        [2, 3, 0, 0, 0]
    );
    assert_eq!(
        sent(&mut session, &mut backend, transport).unwrap(),
        [
            4, 0x82, 1, 2, 1, 0, 0, 0, 0, 0xf1, 0x53, 0x65, 72, 0, 3, 0, 0, 0, 1, 0xf1, 0x53, 0x65,
            73, 0, 0xf5
        ]
    );
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
    let mut args = BATCH;
    args[0] = 3;
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 4, &args).unwrap(),
        [0; 5]
    );
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn small_mtu_allows_single_and_replaces_fragment_offset() {
    let mut session = HistorySession::new();
    let mut backend = golden();
    let transport = link(23);
    let mut body = [0; 19];
    for (i, x) in body.iter_mut().enumerate() {
        *x = u8::try_from(i).unwrap();
    }
    backend
        .records
        .push(HistoryRecord::new(2, HistoryKind::Sport, &body).unwrap());
    cmd(
        &mut session,
        &mut backend,
        transport,
        1,
        &[8, 0, 0, 0, 0, 0, 0, 0, 0],
    )
    .unwrap();
    assert_eq!(
        cmd(
            &mut session,
            &mut backend,
            transport,
            4,
            &[0, 0, 0, 0, 2, 0, 0, 0, 244]
        ),
        Err(Status::Unsupported)
    );
    assert_eq!(
        cmd(
            &mut session,
            &mut backend,
            transport,
            2,
            &[0, 0, 0, 0, 2, 0, 0, 0]
        )
        .unwrap(),
        [2, 0, 0, 0, 19, 0]
    );
    cmd(
        &mut session,
        &mut backend,
        transport,
        3,
        &[2, 0, 0, 0, 0, 0],
    )
    .unwrap();
    let frame = sent(&mut session, &mut backend, transport).unwrap();
    assert_eq!(frame.len(), 20);
    assert_eq!(
        &frame[..19],
        &[4, 0x81, 2, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    );
    cmd(
        &mut session,
        &mut backend,
        transport,
        3,
        &[2, 0, 0, 0, 5, 0],
    )
    .unwrap();
    assert_eq!(
        &sent(&mut session, &mut backend, transport).unwrap()[6..19],
        &[5, 0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    );
    assert_eq!(
        &sent(&mut session, &mut backend, transport).unwrap()[6..11],
        &[16, 0, 16, 17, 18]
    );
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        cmd(
            &mut session,
            &mut backend,
            transport,
            3,
            &[2, 0, 0, 0, 19, 0]
        ),
        Err(Status::Conflict)
    );
}

#[test]
fn generation_change_and_overwrite_prevent_pending_disclosure() {
    let mut session = HistorySession::new();
    let mut backend = golden();
    let transport = link(247);
    cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
    cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap();
    backend.generation += 1;
    assert_eq!(
        sent(&mut session, &mut backend, transport),
        Err(Status::Expired)
    );
    cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
    cmd(&mut session, &mut backend, transport, 2, &BATCH[..8]).unwrap();
    cmd(
        &mut session,
        &mut backend,
        transport,
        3,
        &[1, 0, 0, 0, 0, 0],
    )
    .unwrap();
    backend.records.remove(0);
    assert_eq!(
        sent(&mut session, &mut backend, transport),
        Err(Status::Expired)
    );
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn failed_delivery_can_retry_reopened_query_clears_old_task() {
    let mut session = HistorySession::new();
    let mut backend = golden();
    let transport = link(247);
    cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
    cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap();
    assert_eq!(
        session.send_next(&mut backend, transport, |_| Err(Status::Unavailable)),
        Err(Status::Unavailable)
    );
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 2, &BATCH[..8]),
        Err(Status::Conflict)
    );
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap(),
        [2, 3, 0, 0, 0]
    );
    assert_eq!(
        sent(&mut session, &mut backend, transport).unwrap().len(),
        25
    );
    cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap();
    cmd(
        &mut session,
        &mut backend,
        transport,
        1,
        &[2, 0, 0, 0, 0, 0, 0, 0, 0],
    )
    .unwrap();
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn rejected_link_or_unsubscribe_cannot_emit_stale_bytes() {
    let mut session = HistorySession::new();
    let mut backend = golden();
    let transport = link(247);
    let mut off = transport;
    off.subscribed = false;
    let mut unauth = transport;
    unauth.authenticated = false;
    assert_eq!(
        cmd(&mut session, &mut backend, unauth, 1, &HEART_ALL),
        Err(Status::Unauthenticated)
    );
    cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
    assert_eq!(
        cmd(&mut session, &mut backend, off, 4, &BATCH),
        Err(Status::Unavailable)
    );
    cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap();
    assert_eq!(
        sent(&mut session, &mut backend, off),
        Err(Status::Unavailable)
    );
    assert!(
        sent(&mut session, &mut backend, transport)
            .unwrap()
            .is_empty()
    );
    cmd(&mut session, &mut backend, transport, 4, &BATCH).unwrap();
    assert_eq!(
        sent(&mut session, &mut backend, unauth),
        Err(Status::Unauthenticated)
    );
    assert_eq!(
        cmd(&mut session, &mut backend, transport, 2, &BATCH[..8]),
        Err(Status::Conflict)
    );
}

#[test]
fn every_negotiated_capacity_sends_only_complete_records() {
    let mut backend = Store {
        generation: 7,
        records: (1..=30)
            .map(|id| HistoryRecord::new(id, HistoryKind::HeartRate, &[0; 6]).unwrap())
            .collect(),
    };
    for limit in 20_u8..=244 {
        for (mtu, implementation, asked) in [
            (u16::from(limit) + 3, 244, 244),
            (247, u16::from(limit), 244),
            (247, 244, limit),
        ] {
            let transport = HistoryLink {
                implementation_limit: implementation,
                ..link(mtu)
            };
            let mut session = HistorySession::new();
            cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
            let mut request = [0, 0, 0, 0, 30, 0, 0, 0, asked];
            let answer = cmd(&mut session, &mut backend, transport, 4, &request);
            if limit < 25 {
                assert_eq!(answer, Err(Status::Unsupported));
                continue;
            }
            let count = (limit - 5) / 10;
            assert_eq!(answer.unwrap(), [count, count, 0, 0, 0]);
            let frame = sent(&mut session, &mut backend, transport).unwrap();
            assert_eq!(frame.len(), 5 + 10 * usize::from(count));
            assert_eq!(frame[3], count);
            assert_eq!(
                frame[frame.len() - 1],
                crate::crc8(&frame[..frame.len() - 1])
            );
            request[0] = 29;
            assert_eq!(
                cmd(&mut session, &mut backend, transport, 4, &request).unwrap(),
                [1, 30, 0, 0, 0]
            );
        }
    }
}

#[test]
fn receiver_and_device_exchange_single_fallback_and_batch_end_to_end() {
    use client::{Checkpoint, HistoryClient, HistorySink, Progress, Records};
    struct Committed(Vec<u32>);
    impl HistorySink for Committed {
        fn commit(
            &mut self,
            _prior: Checkpoint,
            _next: Checkpoint,
            records: Records<'_>,
        ) -> Result<(), Status> {
            self.0.extend(records.map(|(id, _)| id));
            Ok(())
        }
    }
    for mtu in [23, 247] {
        let transport = link(mtu);
        let mut backend = golden();
        let mut session = HistorySession::new();
        let mut db = Committed(Vec::new());
        let exchange =
            |session: &mut HistorySession, backend: &mut Store, request: &crate::Frame| {
                let (_, opcode, args) = crate::Frame::decode(request.as_bytes()).unwrap();
                let mut result = Vec::from([0]);
                match cmd(session, backend, transport, opcode, args) {
                    Ok(payload) => result.extend(payload),
                    Err(Status::Unsupported) => result[0] = 5,
                    Err(e) => panic!("unexpected device result {e:?}"),
                }
                crate::Frame::new(4, opcode, &result).unwrap()
            };
        let query = HistoryQuery {
            kind: HistoryKind::HeartRate,
            start: 0,
            end: 0,
        };
        let open = HistoryClient::open(query).unwrap();
        let view =
            HistoryClient::opened(exchange(&mut session, &mut backend, &open).as_bytes()).unwrap();
        let mut client = HistoryClient::start([10; 6], query, view).unwrap();
        let cap = u8::try_from(mtu - 3).unwrap();
        for now in 0..8 {
            if client.progress() != Progress::Active {
                break;
            }
            let mut outgoing = Some(client.request(Some(cap)).unwrap());
            while let Some(request) = outgoing {
                let reply = exchange(&mut session, &mut backend, &request);
                outgoing = client.reply(now, reply.as_bytes()).unwrap();
            }
            let data = sent(&mut session, &mut backend, transport).unwrap();
            if !data.is_empty() {
                assert!(client.data(now, &data, &mut db).unwrap().is_none());
            }
        }
        assert_eq!(client.progress(), Progress::Complete);
        assert_eq!(db.0, [1, 3]);
    }
}

#[test]
fn asynchronously_evicted_selection_still_reports_expired_on_control_retry() {
    let mut backend = golden();
    let transport = link(247);
    let mut session = HistorySession::new();
    cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
    cmd(&mut session, &mut backend, transport, 2, &BATCH[..8]).unwrap();
    let offset = [1, 0, 0, 0, 0, 0];
    cmd(&mut session, &mut backend, transport, 3, &offset).unwrap();
    backend.records.remove(0);
    assert_eq!(
        sent(&mut session, &mut backend, transport),
        Err(Status::Expired)
    );
    for _ in 0..2 {
        assert_eq!(
            cmd(&mut session, &mut backend, transport, 3, &offset),
            Err(Status::Expired)
        );
    }
    assert_eq!(
        cmd(
            &mut session,
            &mut backend,
            transport,
            3,
            &[9, 0, 0, 0, 0, 0]
        ),
        Err(Status::Conflict)
    );
}

#[test]
fn only_valid_metric_values_and_completed_sleep_segments_can_enter_history() {
    for (kind, body) in [
        (HistoryKind::Stress, &[0, 0, 0, 0, 101][..]),
        (HistoryKind::Oxygen, &[0, 0, 0, 0, 0xe9, 3, 0, 0]),
        (HistoryKind::Sleep, &[1, 0, 0, 0, 0, 0, 0, 0, 1]),
        (HistoryKind::Sleep, &[2, 0, 0, 0, 1, 0, 0, 0, 1]),
        (HistoryKind::Sleep, &[0, 0, 0, 0, 1, 0, 0, 0, 6]),
    ] {
        assert!(matches!(
            HistoryRecord::new(1, kind, body),
            Err(Status::Format)
        ));
    }
    assert!(HistoryRecord::new(1, HistoryKind::Sleep, &[1, 0, 0, 0, 2, 0, 0, 0, 5]).is_ok());
    assert!(HistoryRecord::new(1, HistoryKind::Stress, &[0, 0, 0, 0, 100]).is_ok());
    assert!(HistoryRecord::new(1, HistoryKind::Oxygen, &[0, 0, 0, 0, 0xe8, 3, 0, 0]).is_ok());
}

#[test]
fn rejected_reopen_preserves_previous_query_selection_and_pending_transfer() {
    struct RejectOpen(Result<HistorySnapshot, Status>);
    impl HistoryBackend for RejectOpen {
        fn open(&mut self, _query: HistoryQuery) -> Result<HistorySnapshot, Status> {
            self.0
        }
    }
    for (result, status) in [
        (Err(Status::Unavailable), Status::Unavailable),
        (Err(Status::Expired), Status::Expired),
        (
            Ok(HistorySnapshot {
                generation: 3,
                high: 0,
                count: 1,
            }),
            Status::Unavailable,
        ),
    ] {
        let transport = link(247);
        let mut session = HistorySession::new();
        let mut backend = golden();
        cmd(&mut session, &mut backend, transport, 1, &HEART_ALL).unwrap();
        cmd(&mut session, &mut backend, transport, 2, &BATCH[..8]).unwrap();
        let read = [1, 0, 0, 0, 0, 0];
        cmd(&mut session, &mut backend, transport, 3, &read).unwrap();
        assert_eq!(
            cmd(
                &mut session,
                &mut RejectOpen(result),
                transport,
                1,
                &[2, 0, 0, 0, 0, 0, 0, 0, 0]
            ),
            Err(status)
        );
        let original = sent(&mut session, &mut backend, transport).unwrap();
        assert!(original.starts_with(&[4, 0x81, 1, 0, 0, 0, 0, 0]));
        cmd(&mut session, &mut backend, transport, 3, &read).unwrap();
        assert_eq!(
            sent(&mut session, &mut backend, transport).unwrap(),
            original
        );
    }
}
