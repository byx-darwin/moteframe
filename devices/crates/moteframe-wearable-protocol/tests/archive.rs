//! Optional archive extension on minimum-MTU encrypted ATT links.
#![cfg(feature = "archive")]
use moteframe_wearable_protocol::archive::{Bounds, Command, Part, Scope};
const SCOPE: Scope = Scope {
    device: [7; 6],
    generation: 1,
    binding: 2,
    recording: 3,
};
#[test]
fn minimum_mtu_open_carries_the_complete_recording_identity() {
    let open = Command::Open(SCOPE).encode();
    assert_eq!(
        open.as_slice(),
        &[1, 1, 7, 7, 7, 7, 7, 7, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]
    );
    assert_eq!(Command::parse(open.as_slice()), Ok(Command::Open(SCOPE)));
    assert!(Command::parse(&open.as_slice()[..19]).is_err());
    assert!(
        Bounds {
            first: u32::MAX,
            count: 2
        }
        .validate()
        .is_err()
    );
    assert_eq!(
        Command::Read {
            index: 17,
            part: Part::Payload,
            offset: 400
        }
        .encode()
        .as_slice(),
        &[4, 17, 0, 0, 0, 1, 144, 1, 0, 0]
    );
}

use moteframe_wearable_protocol::{
    Frame, SoftwareAuth, Status,
    archive::{Id, Info, Reply, Source, decode_reply, verify_and_store},
    business::BusinessBackend,
    device_proof,
    endpoint::{DataQueue, Endpoint, Link, Product},
    history::HistoryBackend,
    installation_key,
};
use std::collections::BTreeSet;
fn ok<T, E: core::fmt::Debug>(r: Result<T, E>) -> T {
    r.unwrap_or_else(|e| panic!("{e:?}"))
}
#[derive(Default)]
struct Board;
impl BusinessBackend for Board {}
impl HistoryBackend for Board {}
impl Product for Board {
    fn discard_queued_data(&mut self, _: DataQueue) {}
    fn end_session(&mut self) {}
    fn stop_raw_sampling(&mut self) {}
}
const INSTALL: [u8; 16] = [3; 16];
const BODY: &[u8] = b"1234567890123456789012345678901";
const DESC: &[u8] = b"sample-v1";
const META: Info = Info {
    descriptor_bytes: 9,
    descriptor_crc32: 0x9a31_fdfb,
    payload_bytes: 31,
    crc32: 0x13e0_99f1,
};
struct Store {
    scope: Scope,
    allowed: bool,
    live: BTreeSet<u32>,
    saved: BTreeSet<u32>,
    read_count: u32,
}
impl Source for Store {
    fn permitted(&self, id: &[u8; 16], scope: Scope) -> bool {
        self.allowed && *id == INSTALL && scope == self.scope
    }
    fn open(&mut self, _: Scope) -> Result<Bounds, Status> {
        Ok(Bounds {
            first: self.live.first().copied().unwrap_or(0),
            count: u32::try_from(self.live.len()).map_err(|_| Status::Format)?,
        })
    }
    fn info(&mut self, id: Id) -> Result<Info, Status> {
        if self.live.contains(&id.index) && id.scope == self.scope {
            Ok(META)
        } else {
            Err(Status::Expired)
        }
    }
    fn read(&mut self, id: Id, part: Part, off: u32, out: &mut [u8]) -> Result<(), Status> {
        self.info(id)?;
        self.read_count += 1;
        let bytes = if part == Part::Payload { BODY } else { DESC };
        let off = off as usize;
        out.copy_from_slice(&bytes[off..off + out.len()]);
        Ok(())
    }
    fn confirm(&mut self, id: Id, crc: u32) -> Result<(), Status> {
        if crc != META.crc32 || id.scope != self.scope {
            return Err(Status::Conflict);
        }
        if self.live.remove(&id.index) {
            self.saved.insert(id.index);
            Ok(())
        } else {
            self.replay(id, crc)
        }
    }
    fn replay(&mut self, id: Id, crc: u32) -> Result<(), Status> {
        if id.scope == self.scope && self.saved.contains(&id.index) && crc == META.crc32 {
            Ok(())
        } else {
            Err(Status::Expired)
        }
    }
}
fn store() -> Store {
    Store {
        scope: SCOPE,
        allowed: true,
        live: (1..=4).collect(),
        saved: BTreeSet::new(),
        read_count: 0,
    }
}
fn endpoint(id: [u8; 16], cap: u16) -> Endpoint {
    let mut ep = Endpoint::new();
    let mut board = Board;
    ep.update(
        &mut board,
        Link {
            encrypted: true,
            control_notify: true,
            data_notify: true,
            att_mtu: cap + 3,
            value_limit: cap,
        },
    );
    let mut auth = SoftwareAuth::new(SCOPE.device, [11; 16], || Ok([22; 16]));
    let key = installation_key(&[11; 16], &SCOPE.device, &id);
    let proof = device_proof(&key, &SCOPE.device, &id, &[22; 16]);
    for (op, args) in [(1, &id), (2, &proof)] {
        ok(ep.control(
            &mut board,
            &mut auth,
            10,
            ok(Frame::new(0, op, args)).as_bytes(),
            |val| {
                assert_eq!(val[2], 0);
                Ok(())
            },
        ));
    }
    ep
}
fn exchange(ep: &mut Endpoint, s: &mut Store, c: Command) -> Result<Vec<u8>, Status> {
    ep.archive_request(s, c.encode().as_slice())?;
    let mut body = Vec::new();
    ep.archive_reply(s, |reply| {
        body.extend_from_slice(reply);
        Ok(())
    })?;
    Ok(body)
}
fn view(ep: &mut Endpoint, s: &mut Store, c: Command) -> Bounds {
    let raw = ok(exchange(ep, s, c));
    let Reply::Bounds(b) = ok(decode_reply(c, &raw)) else {
        panic!("expected bounds")
    };
    b
}
fn page(ep: &mut Endpoint, s: &mut Store, b: Bounds, ordinal: u32) -> Vec<u32> {
    let c = Command::Page(ordinal);
    let raw = ok(exchange(ep, s, c));
    let Reply::Page(p) = ok(decode_reply(c, &raw)) else {
        panic!("page")
    };
    ok(p.indices(b, ordinal)).collect()
}
fn receive(ep: &mut Endpoint, s: &mut Store, index: u32) -> [Command; 2] {
    let info = Command::Info(index);
    let reply = ok(exchange(ep, s, info));
    let Reply::Info(meta) = ok(decode_reply(info, &reply)) else {
        panic!("info")
    };
    let mut parts = [vec![], vec![]];
    for (part, out) in [Part::Descriptor, Part::Payload]
        .into_iter()
        .zip(&mut parts)
    {
        let length = if part == Part::Descriptor {
            usize::from(meta.descriptor_bytes)
        } else {
            meta.payload_bytes as usize
        };
        while out.len() < length {
            let read = Command::Read {
                index,
                part,
                offset: ok(u32::try_from(out.len())),
            };
            let raw = ok(exchange(ep, s, read));
            let Reply::Data(chunk) = ok(decode_reply(read, &raw)) else {
                panic!("chunk")
            };
            ok(chunk.next_offset(meta));
            out.extend_from_slice(chunk.bytes);
        }
    }
    ok(verify_and_store(
        Id {
            scope: SCOPE,
            index,
        },
        meta,
        &parts[0],
        &parts[1],
        |_, d, b| {
            assert_eq!(d, DESC);
            assert_eq!(b, BODY);
            Ok(())
        },
    ))
}
fn ack(ep: &mut Endpoint, s: &mut Store, pair: [Command; 2]) -> Result<(), Status> {
    for cmd in pair {
        let raw = exchange(ep, s, cmd)?;
        decode_reply(cmd, &raw)?;
    }
    Ok(())
}
#[test]
fn ordered_pages_and_offsets_survive_handle_change_and_late_append_at_minimum_mtu() {
    let mut ep = endpoint(INSTALL, 20);
    let mut s = store();
    let hello = Command::Hello;
    assert!(matches!(
        decode_reply(hello, &ok(exchange(&mut ep, &mut s, hello))),
        Ok(Reply::Hello)
    ));
    let bounds = view(&mut ep, &mut s, Command::Open(SCOPE));
    assert_eq!(bounds, Bounds { first: 1, count: 4 });
    assert_eq!(page(&mut ep, &mut s, bounds, 0), [1, 2, 3]);
    for id in [1, 2] {
        let pair = receive(&mut ep, &mut s, id);
        ok(ack(&mut ep, &mut s, pair));
    }
    s.live.insert(5);
    ep.disconnect(&mut Board);
    assert_eq!(
        ep.archive_request(&s, Command::Page(2).encode().as_slice()),
        Err(Status::Unauthenticated)
    );
    let mut ep = endpoint(INSTALL, 20);
    assert_eq!(
        view(&mut ep, &mut s, Command::Open(SCOPE)),
        Bounds { first: 3, count: 3 }
    );
    assert_eq!(view(&mut ep, &mut s, Command::Restore(bounds)), bounds);
    assert_eq!(page(&mut ep, &mut s, bounds, 2), [3, 4]);
    for id in [3, 4] {
        let pair = receive(&mut ep, &mut s, id);
        ok(ack(&mut ep, &mut s, pair));
    }
    let c = Command::Info(5);
    assert!(matches!(
        decode_reply(c, &ok(exchange(&mut ep, &mut s, c))),
        Err(Status::Expired)
    ));
    assert_eq!(
        view(&mut ep, &mut s, Command::Open(SCOPE)),
        Bounds { first: 5, count: 1 }
    );
    let last = receive(&mut ep, &mut s, 5);
    ok(ack(&mut ep, &mut s, last));
    let mut ep = endpoint(INSTALL, 20);
    assert_eq!(
        view(&mut ep, &mut s, Command::Open(SCOPE)),
        Bounds { first: 0, count: 0 }
    );
    ok(ack(&mut ep, &mut s, last));
    assert_eq!(s.saved.len(), 5);
}

#[test]
fn lost_grant_and_stale_confirmation_fragments_cannot_release_other_records() {
    let mut s = store();
    let mut ep = endpoint(INSTALL, 244);
    view(&mut ep, &mut s, Command::Open(SCOPE));
    let read = Command::Read {
        index: 1,
        part: Part::Payload,
        offset: 4,
    };
    ok(ep.archive_request(&s, read.encode().as_slice()));
    s.allowed = false;
    assert_eq!(
        ep.archive_reply(&mut s, |_| panic!("expired queued content")),
        Err(Status::Forbidden)
    );
    assert_eq!(s.read_count, 0);
    s.allowed = true;
    view(&mut ep, &mut s, Command::Open(SCOPE));
    let old = receive(&mut ep, &mut s, 1);
    s.scope = Scope {
        binding: 20,
        generation: 2,
        ..SCOPE
    };
    let scope = s.scope;
    view(&mut ep, &mut s, Command::Open(scope));
    assert_eq!(
        ep.archive_request(&s, old[0].encode().as_slice()),
        Err(Status::Conflict)
    );
    let arm = Command::AckScope(scope);
    let bytes = ok(exchange(&mut ep, &mut s, arm));
    assert!(matches!(decode_reply(arm, &bytes), Ok(Reply::Armed)));
    let bytes = ok(exchange(&mut ep, &mut s, old[1]));
    assert!(matches!(
        decode_reply(old[1], &bytes),
        Err(Status::Conflict)
    ));
    assert_eq!(s.saved.len(), 0);
    let mut guest = endpoint([8; 16], 20);
    assert_eq!(
        guest.archive_request(&s, Command::Open(scope).encode().as_slice()),
        Err(Status::Forbidden)
    );
}

#[test]
fn corrupt_or_uncommitted_whole_records_and_malformed_fragments_produce_no_receipt() {
    let id = Id {
        scope: SCOPE,
        index: 12,
    };
    assert_eq!(
        verify_and_store(id, META, b"xample-v1", BODY, |_, _, _| Err(
            Status::SaveFailed
        )),
        Err(Status::Format)
    );
    for payload in [b"0234567890123456789012345678901".as_slice(), &BODY[..8]] {
        assert_eq!(
            verify_and_store(id, META, DESC, payload, |_, _, _| panic!("corrupt commit")),
            Err(Status::Format)
        );
    }
    assert_eq!(
        verify_and_store(id, META, DESC, BODY, |_, _, _| Err(Status::SaveFailed)),
        Err(Status::SaveFailed)
    );
    let c = Command::Read {
        index: 1,
        part: Part::Descriptor,
        offset: 1,
    };
    let mut raw = vec![4, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0]; // No progress before EOF.
    let Reply::Data(chunk) = ok(decode_reply(c, &raw)) else {
        panic!("chunk")
    };
    assert_eq!(chunk.next_offset(META), Err(Status::Format));
    raw[7] = 2;
    assert!(decode_reply(c, &raw).is_err());
    assert!(decode_reply(Command::Info(2), &[3, 88]).is_err());
}

#[test]
fn optional_archive_read_runs_without_the_unrelated_realtime_notification_subscription() {
    let mut ep = endpoint(INSTALL, 20);
    let mut s = store();
    ep.update(
        &mut Board,
        Link {
            encrypted: true,
            control_notify: true,
            data_notify: false,
            att_mtu: 23,
            value_limit: 20,
        },
    );
    assert_eq!(
        view(&mut ep, &mut s, Command::Open(SCOPE)),
        Bounds { first: 1, count: 4 }
    );
}

#[test]
fn archive_diagnostics_do_not_print_record_ids_or_payload_checksums() {
    let id = Id {
        scope: SCOPE,
        index: 123_456_789,
    };
    for text in [
        format!("{id:?}"),
        format!("{:?}", Command::Info(id.index)),
        format!("{META:?}"),
    ] {
        assert!(!text.contains("123456789"));
        assert!(!text.contains(&META.crc32.to_string()));
    }
}
