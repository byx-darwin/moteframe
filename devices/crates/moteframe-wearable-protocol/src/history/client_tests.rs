#![allow(clippy::unwrap_used)]
extern crate std;
use super::*;
use crate::history::HistoryKind;
use std::vec::Vec;

const ALL: HistoryQuery = HistoryQuery {
    kind: HistoryKind::HeartRate,
    start: 0,
    end: 0,
};
const TWO: HistorySnapshot = HistorySnapshot {
    generation: 1,
    high: 3,
    count: 2,
};
const DEV: [u8; 6] = [11; 6];
struct Sink {
    ids: Vec<u32>,
    fail: bool,
}
impl HistorySink for Sink {
    fn commit(
        &mut self,
        previous: Checkpoint,
        next: Checkpoint,
        records: Records<'_>,
    ) -> Result<(), Status> {
        if self.fail {
            return Err(Status::SaveFailed);
        }
        let old = self.ids.len();
        for (number, bytes) in records {
            assert_eq!(bytes.len(), previous.query.kind.record_len());
            self.ids.push(number);
        }
        assert_eq!(
            next.stored - previous.stored,
            u32::try_from(self.ids.len() - old).unwrap()
        );
        assert_eq!(self.ids.last().copied(), Some(next.cursor));
        Ok(())
    }
}
fn reply(op: u8, payload: &[u8]) -> Frame {
    Frame::new(4, op, payload).unwrap()
}
fn fragment(id: u32, off: u16, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Vec::from([4, 0x81]);
    frame.extend_from_slice(&id.to_le_bytes());
    frame.extend_from_slice(&off.to_le_bytes());
    frame.extend_from_slice(bytes);
    frame.push(crate::crc8(&frame));
    frame
}
const BATCH_DATA: [u8; 25] = [
    4, 0x82, 1, 2, 1, 0, 0, 0, 0, 0xf1, 0x53, 0x65, 72, 0, 3, 0, 0, 0, 1, 0xf1, 0x53, 0x65, 73, 0,
    0xf5,
];
#[test]
fn published_batch_commits_atomically_advances_only_on_success() {
    let mut c = HistoryClient::start(DEV, ALL, TWO).unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: true,
    };
    let req = c.request(Some(244)).unwrap();
    assert_eq!(req.as_bytes(), [4, 4, 0, 0, 0, 0, 3, 0, 0, 0, 244, 0xbf]);
    let ack = reply(4, &[0, 2, 3, 0, 0, 0]);
    c.reply(0, ack.as_bytes()).unwrap();
    assert!(matches!(
        c.data(1, &BATCH_DATA, &mut sink),
        Err(Status::SaveFailed)
    ));
    assert_eq!((c.checkpoint().cursor, c.checkpoint().stored), (0, 0));
    c.request(Some(244)).unwrap();
    c.reply(2, ack.as_bytes()).unwrap();
    sink.fail = false;
    c.data(3, &BATCH_DATA, &mut sink).unwrap();
    c.data(4, &BATCH_DATA, &mut sink).unwrap();
    assert_eq!(sink.ids, [1, 3]);
    assert_eq!((c.checkpoint().cursor, c.checkpoint().stored), (3, 2));
    c.request(Some(244)).unwrap();
    c.reply(5, reply(4, &[0, 0, 0, 0, 0, 0]).as_bytes())
        .unwrap();
    assert_eq!(c.progress(), Progress::Complete);
}
#[test]
fn same_gap_retries_twice_no_progress_from_duplicate_bytes() {
    let mut c = HistoryClient::start(DEV, ALL, TWO).unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    c.request(None).unwrap();
    let read = c
        .reply(0, reply(2, &[0, 1, 0, 0, 0, 6, 0]).as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(&read.as_bytes()[2..8], [1, 0, 0, 0, 0, 0]);
    let ack = reply(3, &[0]);
    c.reply(10, ack.as_bytes()).unwrap();
    c.data(100, &fragment(1, 0, &[1, 2]), &mut sink).unwrap();
    c.data(5099, &fragment(1, 0, &[1, 2]), &mut sink).unwrap();
    assert!(c.timeout(5099).unwrap().is_none());
    let retry = c.timeout(5100).unwrap().unwrap();
    assert_eq!(&retry.as_bytes()[2..8], [1, 0, 0, 0, 2, 0]);
    c.reply(5101, ack.as_bytes()).unwrap();
    assert_eq!(
        c.timeout(10101).unwrap().unwrap().as_bytes(),
        retry.as_bytes()
    );
    c.reply(10102, ack.as_bytes()).unwrap();
    assert!(c.timeout(15102).unwrap().is_none());
    assert_eq!(c.progress(), Progress::Partial);
    assert_eq!(c.checkpoint().cursor, 0);
    assert_eq!(sink.ids.len(), 0);
}
#[test]
fn resume_original_count_and_generation_determine_completion() {
    let original = HistorySnapshot {
        generation: 9,
        high: 102,
        count: 3,
    };
    let prior = Checkpoint {
        device: DEV,
        query: ALL,
        original,
        cursor: 100,
        stored: 1,
    };
    let now = HistorySnapshot {
        generation: 9,
        high: 103,
        count: 2,
    };
    let mut c = HistoryClient::resume(prior, DEV, ALL, now).unwrap();
    let req = c.request(None).unwrap();
    assert_eq!(&req.as_bytes()[2..10], [100, 0, 0, 0, 102, 0, 0, 0]);
    c.reply(0, reply(2, &[0, 102, 0, 0, 0, 6, 0]).as_bytes())
        .unwrap();
    c.reply(1, reply(3, &[0]).as_bytes()).unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    c.data(10, &fragment(102, 3, &[0, 72, 0]), &mut sink)
        .unwrap();
    c.data(11, &fragment(102, 0, &[3, 0, 0]), &mut sink)
        .unwrap();
    assert_eq!((c.checkpoint().cursor, c.checkpoint().stored), (102, 2));
    c.request(None).unwrap();
    c.reply(12, reply(2, &[0, 0, 0, 0, 0, 0, 0]).as_bytes())
        .unwrap();
    assert_eq!(c.progress(), Progress::Partial);
    let prior_two = Checkpoint {
        original: HistorySnapshot {
            count: 2,
            ..original
        },
        ..c.checkpoint()
    };
    let mut complete = HistoryClient::resume(prior_two, DEV, ALL, now).unwrap();
    complete.request(None).unwrap();
    complete
        .reply(1, reply(2, &[0, 0, 0, 0, 0, 0, 0]).as_bytes())
        .unwrap();
    assert_eq!(complete.progress(), Progress::Complete);
    let expired = HistoryClient::resume(
        prior,
        DEV,
        ALL,
        HistorySnapshot {
            generation: 10,
            ..now
        },
    )
    .unwrap();
    assert_eq!(expired.progress(), Progress::Partial);
    assert_eq!(expired.checkpoint(), prior);
    assert!(matches!(
        HistoryClient::resume(prior, [1; 6], ALL, now),
        Err(Status::Conflict)
    ));
}

#[test]
fn invalid_first_fragment_and_timeouts_share_the_same_gap_budget() {
    let mut client = HistoryClient::start(DEV, ALL, TWO).unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    client.request(None).unwrap();
    client
        .reply(0, reply(2, &[0, 1, 0, 0, 0, 6, 0]).as_bytes())
        .unwrap();
    let ack = reply(3, &[0]);
    client.reply(1, ack.as_bytes()).unwrap();
    assert!(
        client
            .data(2, &fragment(1, 6, &[99]), &mut sink)
            .unwrap()
            .is_some()
    );
    client.reply(3, ack.as_bytes()).unwrap();
    assert!(client.timeout(5003).unwrap().is_some());
    client.reply(5004, ack.as_bytes()).unwrap();
    assert!(client.timeout(10004).unwrap().is_none());
    assert_eq!(client.progress(), Progress::Partial);
}

#[test]
fn impossible_extra_record_ends_partial_preserving_last_commit() {
    let mut client = HistoryClient::resume(
        Checkpoint {
            device: DEV,
            query: ALL,
            original: HistorySnapshot { count: 1, ..TWO },
            stored: 1,
            cursor: 1,
        },
        DEV,
        ALL,
        TWO,
    )
    .unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    client.request(None).unwrap();
    client
        .reply(0, reply(2, &[0, 3, 0, 0, 0, 6, 0]).as_bytes())
        .unwrap();
    client.reply(1, reply(3, &[0]).as_bytes()).unwrap();
    assert!(matches!(
        client.data(2, &fragment(3, 0, &[0; 6]), &mut sink),
        Err(Status::Conflict)
    ));
    assert_eq!(client.progress(), Progress::Partial);
    assert_eq!(client.checkpoint().stored, 1);
    assert_eq!(sink.ids.len(), 0);
}

#[test]
fn invalid_batch_times_out_twice_and_keeps_original_cursor() {
    let mut client = HistoryClient::start(DEV, ALL, TWO).unwrap();
    let req = client.request(Some(244)).unwrap();
    let ack = reply(4, &[0, 2, 3, 0, 0, 0]);
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    let mut invalid = BATCH_DATA;
    invalid[14] = 1;
    invalid[24] = crate::crc8(&invalid[..24]);
    for start in [0, 5001, 10002] {
        client.reply(start, ack.as_bytes()).unwrap();
        client.data(start + 4999, &invalid, &mut sink).unwrap();
        let retry = client.timeout(start + 5000).unwrap();
        if start == 10002 {
            assert!(retry.is_none());
        } else {
            assert_eq!(retry.unwrap().as_bytes(), req.as_bytes());
        }
    }
    assert_eq!(client.progress(), Progress::Partial);
    assert_eq!(client.checkpoint().stored, 0);
    assert_eq!(sink.ids.len(), 0);
}

#[test]
fn unavailable_finishes_outstanding_control_and_next_request_can_proceed() {
    for op in [2, 3, 4] {
        let mut client = HistoryClient::start(DEV, ALL, TWO).unwrap();
        client.request((op == 4).then_some(244)).unwrap();
        if op == 3 {
            client
                .reply(1, reply(2, &[0, 1, 0, 0, 0, 6, 0]).as_bytes())
                .unwrap();
        }
        assert!(matches!(
            client.reply(2, reply(op, &[4]).as_bytes()),
            Err(Status::Unavailable)
        ));
        let retried = client.request(None).unwrap();
        assert_eq!(&retried.as_bytes()[..10], &[4, 2, 0, 0, 0, 0, 3, 0, 0, 0]);
    }
}

#[test]
fn oversize_or_bad_stress_content_never_reaches_sink() {
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    let mut client = HistoryClient::start(
        DEV,
        HistoryQuery {
            kind: HistoryKind::Sport,
            ..ALL
        },
        TWO,
    )
    .unwrap();
    client.request(None).unwrap();
    client
        .reply(0, reply(2, &[0, 1, 0, 0, 0, 19, 0]).as_bytes())
        .unwrap();
    client.reply(0, reply(3, &[0]).as_bytes()).unwrap();
    // At the initial ATT MTU 23 only 11 content bytes can arrive in one 04/81.
    assert!(
        client
            .data(20, &fragment(1, 0, &[0; 19]), &mut sink)
            .unwrap()
            .is_none()
    );
    let retry = client.timeout(5000).unwrap().unwrap();
    assert_eq!(&retry.as_bytes()[6..8], [0, 0]);
    let mut stress = HistoryClient::start(
        DEV,
        HistoryQuery {
            kind: HistoryKind::Stress,
            ..ALL
        },
        TWO,
    )
    .unwrap();
    stress.request(None).unwrap();
    stress
        .reply(0, reply(2, &[0, 1, 0, 0, 0, 5, 0]).as_bytes())
        .unwrap();
    stress.reply(0, reply(3, &[0]).as_bytes()).unwrap();
    assert!(
        stress
            .data(1, &fragment(1, 0, &[0, 0, 0, 0, 101]), &mut sink)
            .unwrap()
            .is_some()
    );
    let mut event = Vec::from([
        4, 0x82, 5, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 101,
    ]);
    event.push(crate::crc8(&event));
    let mut batch = HistoryClient::start(
        DEV,
        HistoryQuery {
            kind: HistoryKind::Stress,
            ..ALL
        },
        TWO,
    )
    .unwrap();
    batch.request(Some(244)).unwrap();
    batch
        .reply(0, reply(4, &[0, 2, 3, 0, 0, 0]).as_bytes())
        .unwrap();
    batch.data(1, &event, &mut sink).unwrap();
    assert_eq!(batch.checkpoint().cursor, 0);
    assert_eq!(sink.ids.len(), 0);
}

#[test]
fn current_att_limit_clamps_batch_request_and_allows_negotiated_large_single() {
    let mut client = HistoryClient::start(
        DEV,
        HistoryQuery {
            kind: HistoryKind::Sport,
            ..ALL
        },
        TWO,
    )
    .unwrap();
    assert_eq!(client.set_value_limit(19), Err(Status::Format));
    client.set_value_limit(28).unwrap();
    let request = client.request(Some(244)).unwrap();
    assert_eq!(request.as_bytes()[10], 28);
    let select = client.reply(1, reply(4, &[5]).as_bytes()).unwrap().unwrap();
    assert_eq!(select.as_bytes()[1], 2);
    client
        .reply(2, reply(2, &[0, 1, 0, 0, 0, 19, 0]).as_bytes())
        .unwrap();
    client.reply(3, reply(3, &[0]).as_bytes()).unwrap();
    let mut sink = Sink {
        ids: Vec::new(),
        fail: false,
    };
    client
        .data(4, &fragment(1, 0, &[0; 19]), &mut sink)
        .unwrap();
    assert_eq!(sink.ids, [1]);
}
