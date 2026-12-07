#![cfg(feature = "radio-initiator")]

use core::num::NonZeroU16;

use fr802x_common::radio::initiator::DirectInitiator;
use fr802x_common::radio::scanner::PassiveScanWindow;

const REQUEST: [u8; 34] = [
    1, 2, 3, 4, 5, 0xc6, 7, 8, 9, 10, 11, 0xc7, 0x70, 0x83, 0x32, 0x9a, 0x9a, 0x78, 0x56, 2, 0, 0,
    24, 0, 0, 0, 0xf4, 1, 0xff, 0xff, 0xff, 0xff, 0x1f, 11,
];

#[test]
fn direct_initiation_records_match_legacy_rom() {
    let scan = PassiveScanWindow::new(20, NonZeroU16::MAX).unwrap();
    for (header, peer_type, tx_header) in [(0x2245, 0, 0x2205), (0x22c5, 1, 0x2285)] {
        let records = DirectInitiator::new(scan, header, REQUEST)
            .unwrap()
            .prepare(0x0123_4567, 125)
            .unwrap();
        let mut expected = [0; 74];
        for (offset, word) in [
            (0x00, 0x060e),
            (0x02, 0x0021),
            (0x06, 0x2000),
            (0x08, 0x0201),
            (0x0a, 0x0403),
            (0x0c, 0xc605),
            (0x0e, 0xbed6),
            (0x10, 0x8e89),
            (0x12, 0x5555),
            (0x14, 0x0055),
            (0x18, 0x8027),
            (0x1a, 7),
            (0x1e, 0x8014),
            (0x24, 0x0346),
            (0x2e, 0x0015),
            (0x30, 20),
            (0x32, 24),
            (0x3c, 0x0807),
            (0x3e, 0x0a09),
            (0x40, 0xc70b),
            (0x42, peer_type),
            (0x44, 0x0346),
            (0x46, 0x0015),
            (0x48, 24),
            (0x4a, 0x0015),
            (0x4c, 24),
        ] {
            expected[offset / 2] = word;
        }
        assert_eq!(records.control, expected);
        assert_eq!(
            records.scheduler,
            [0x2802, 0x4567, 0x0123, 499, 0x54, 0x30d4, 0, 0xf00]
        );
        assert_eq!(records.tx_descriptor, [0, tx_header, 0x1984, 0, 0, 0, 0, 0]);
        assert_eq!(records.ll_data, REQUEST[12..]);
    }
}

#[test]
fn direct_initiation_handles_period_and_clock_wrap() {
    let scan = PassiveScanWindow::new(4, NonZeroU16::MAX).unwrap();
    let mut packet = REQUEST;
    packet[22] = 12;
    let direct = DirectInitiator::new(scan, 0x22c5, packet).unwrap();
    for (clock, expected_hint) in [
        (0x0123_4567, 9),
        (36, 2),
        (37, 13),
        (47, 11),
        (48, 11),
        (0x1000_0000, 11),
    ] {
        let records = direct.prepare(clock, 624).unwrap();
        for offset in [0x2e, 0x46, 0x4a] {
            assert_eq!(records.control[offset / 2], expected_hint);
        }
        assert_eq!(records.scheduler[3], 0);
        assert_eq!(records.scheduler[5], 0x09c4);
    }
    assert!(direct.prepare(0, 625).is_none());
}

#[test]
fn direct_initiation_rejects_inputs_outside_the_verified_profile() {
    let scan = PassiveScanWindow::new(4, NonZeroU16::MAX).unwrap();
    for header in [0x2205, 0x22e5, 0x2145, 0x2240] {
        assert!(DirectInitiator::new(scan, header, REQUEST).is_none());
    }
    for (field, value) in [(5, 0x86), (19, 1), (20, 1), (22, 5)] {
        let mut packet = REQUEST;
        packet[field] = value;
        assert!(DirectInitiator::new(scan, 0x2245, packet).is_none());
    }
}

#[test]
fn central_data_record_and_tx_first_slot_match_legacy_rom() {
    use fr802x_common::radio::records::{LinkControl, central_connection_slot};

    for (link_id, event_limit, tx_offset, control_offset, clock) in [
        (0, 45, 0x0d18, 0x0150, 0x0123_4567_u32),
        (1, 20, 0x0d38, 0x01e4, 8),
        (1, 9, 0x0d38, 0x01e4, 0x0fff_ffff),
    ] {
        let config = LinkControl {
            access_address: 0x9a32_8370,
            crc_init: 0x56_789a,
            channel_map: [0xfd, 0xff, 0xff, 0xff, 0x1f],
            hop: 11,
            event_limit,
            receive_window: 0x8380,
            link_id,
            tx_offset,
        };
        let mut expected = [0; 74];
        for (offset, word) in [
            (0x00, 2),
            (0x02, 0x20 | (u16::from(link_id) << 8)),
            (0x06, 0x1100),
            (0x0e, 0x8370),
            (0x10, 0x9a32),
            (0x12, 0x789a),
            (0x14, 0x0056),
            (0x18, 0x8b00),
            (0x1a, 7),
            (0x1e, 14),
            (0x24, tx_offset / 4),
            (0x2e, event_limit),
            (0x30, event_limit),
            (0x32, 0xfffd),
            (0x34, 0xffff),
            (0x36, 0x0b1f),
            (0x38, 251),
        ] {
            expected[offset / 2] = word;
        }
        assert_eq!(config.encode_central(), expected);
        let [a, b, c, d] = clock.to_le_bytes();
        assert_eq!(
            central_connection_slot(clock, 624, control_offset, 966),
            [
                2,
                u16::from_le_bytes([a, b]),
                u16::from_le_bytes([c, d]),
                624,
                control_offset / 4,
                966,
                0,
                0xf00
            ],
        );
        assert_eq!(config.encode()[0], 3);
        assert_eq!(config.encode()[0x1e / 2], 0x8380);
    }
}

#[test]
fn completed_initiation_follows_the_rom_calendar_only_after_a_matching_transmission() {
    use fr802x_common::radio::{initiator::InitiatorRx, records::TX_DONE};

    let scan = PassiveScanWindow::new(20, NonZeroU16::MAX).unwrap();
    let initiator = DirectInitiator::new(scan, 0x22c5, REQUEST).unwrap();
    let payload = [7, 8, 9, 10, 11, 0xc7, 2, 1, 6, 5, 3];
    let rx = InitiatorRx {
        status: 0,
        link_id: 0,
        phy: 0,
        header: 0x0b40,
        payload: &payload,
        coarse: 0x0123_4570,
        fine_countdown: 400,
    };
    assert_eq!(
        initiator.completed_anchor(rx, TX_DONE, 47, 0),
        Some(0x0123_45c0)
    );
    assert_eq!(
        initiator.completed_anchor(rx, TX_DONE, 47, 20),
        Some(0x0123_4620)
    );
    assert_eq!(initiator.completed_anchor(rx, 0, 47, 0), None);
    for candidate in [
        InitiatorRx { status: 0x04, ..rx },
        InitiatorRx { link_id: 1, ..rx },
        InitiatorRx { phy: 1, ..rx },
        InitiatorRx {
            header: 0x0b00,
            ..rx
        },
        InitiatorRx {
            header: 0x0b42,
            ..rx
        },
        InitiatorRx {
            header: 0x0a40,
            ..rx
        },
        InitiatorRx {
            fine_countdown: 625,
            ..rx
        },
        InitiatorRx {
            payload: &[7, 8, 9, 10, 11, 0xc8, 2, 1, 6, 5, 3],
            ..rx
        },
    ] {
        assert_eq!(initiator.completed_anchor(candidate, TX_DONE, 47, 0), None);
    }
    assert_eq!(initiator.completed_anchor(rx, TX_DONE, 47, 25), None);

    let target = [7, 8, 9, 10, 11, 0xc7, 1, 2, 3, 4, 5, 0xc6];
    let directed = InitiatorRx {
        header: 0x0cc1,
        payload: &target,
        ..rx
    };
    assert!(
        initiator
            .completed_anchor(directed, TX_DONE, 47, 0)
            .is_some()
    );
    assert_eq!(
        initiator.completed_anchor(
            InitiatorRx {
                header: 0x0c41,
                ..directed
            },
            TX_DONE,
            47,
            0
        ),
        None
    );

    let mut short = REQUEST;
    short[22] = 12;
    let short_initiator = DirectInitiator::new(scan, 0x2245, short).unwrap();
    let wrap = InitiatorRx {
        header: 0x0b00,
        coarse: 0x0fff_ffff,
        fine_countdown: 1,
        ..rx
    };
    assert_eq!(
        short_initiator.completed_anchor(wrap, TX_DONE, 47, 0),
        Some(48)
    );
    assert_eq!(
        short_initiator.completed_anchor(wrap, TX_DONE, 47, 12),
        Some(96)
    );
}

#[test]
fn shared_central_link_uses_the_verified_phase_zero_calendar() {
    use fr802x_common::radio::connection::ConnectionRequest;

    let request = ConnectionRequest::<false> {
        initiator: [0xcd, 0x1f, 0x86, 0xe2, 0xc4, 0xc0],
        initiator_random: true,
        access_address: 0x9a32_8370,
        crc_init: 0x00a3_b5c7,
        window_size: 2,
        window_offset: 0,
        interval: 24,
        latency: 0,
        supervision_timeout: 500,
        channel_map: [0xff, 0xff, 0xff, 0xff, 0x1f],
        hop: 11,
        sca: 0,
    };
    let link = request.central_data_link_on_calendar(0x0fff_ffd0).unwrap();
    let first = link.event(0);
    let second = link.event(1);
    assert_eq!(first.counter, 0);
    assert_eq!(
        (first.slot[1], first.slot[2], first.slot[3]),
        (0xffd0, 0xfff, 624)
    );
    assert_eq!(
        (second.counter, second.slot[1], second.slot[2]),
        (1, 0x30, 0)
    );
    assert_eq!(second.unmapped_before_hop, 11);
}

#[test]
fn central_calendar_does_not_reuse_a_missed_slot_and_times_out_across_wrap() {
    use fr802x_common::radio::{
        CLOCK_MASK,
        connection::{CentralSchedule, CentralScheduleAction, ConnectionRequest},
    };

    let request: ConnectionRequest = ConnectionRequest {
        initiator: [1, 2, 3, 4, 5, 0xc6],
        initiator_random: true,
        access_address: 0x9a32_8370,
        crc_init: 0x56789a,
        window_size: 2,
        window_offset: 0,
        interval: 24,
        latency: 0,
        supervision_timeout: 72,
        channel_map: [0xff, 0xff, 0xff, 0xff, 0x1f],
        hop: 11,
        sca: 0,
    };
    let anchor = CLOCK_MASK - 6;
    let link = request.central_data_link_on_calendar(anchor).unwrap();
    // If the initiator returns too late for E0, never transmit in its past
    // slot. Keep the negotiated anchor, event counter and channel sequence.
    let mut missed = CentralSchedule::new(link);
    assert!(matches!(
        missed.next(anchor + 1, 12),
        CentralScheduleAction::Skipped
    ));
    let e1 = (anchor + 96) & CLOCK_MASK;
    let CentralScheduleAction::Submit { event, restore_hop } = missed.next(e1 - 2, 12) else {
        panic!("the next establishment event must remain schedulable");
    };
    assert_eq!(event.counter, 1);
    assert_eq!(event.unmapped_before_hop, 11);
    assert!(restore_hop);
    assert!(!missed.connected());
    assert!(missed.received(e1));

    let mut never_synchronized = CentralSchedule::new(link);
    for attempt in 0..8 {
        assert!(matches!(
            never_synchronized.next((anchor + 96 * attempt + 1) & CLOCK_MASK, 12),
            CentralScheduleAction::Skipped
        ));
    }
    assert!(matches!(
        never_synchronized.next((anchor + 96 * 8 - 12) & CLOCK_MASK, 12),
        CentralScheduleAction::Expired
    ));

    let mut schedule = CentralSchedule::new(link);
    assert!(matches!(
        schedule.next(anchor - 13, 12),
        CentralScheduleAction::Waiting
    ));
    let CentralScheduleAction::Submit { event, restore_hop } = schedule.next(anchor - 12, 12)
    else {
        panic!("first connection event must be scheduled");
    };
    assert_eq!(event.counter, 0);
    assert!(!restore_hop);
    assert!(!schedule.connected());
    assert!(schedule.received(anchor));
    assert!(!schedule.received(anchor + 1));
    schedule.completed();
    let at = |interval: u32| (anchor + interval * 96) & CLOCK_MASK;
    assert!(matches!(
        schedule.next(at(1) + 1, 12),
        CentralScheduleAction::Skipped
    ));
    let CentralScheduleAction::Submit { event, restore_hop } = schedule.next(at(2) - 2, 12) else {
        panic!("the next usable event must be submitted");
    };
    assert_eq!(event.counter, 2);
    assert_eq!(event.unmapped_before_hop, 22);
    assert!(restore_hop);
    schedule.completed();
    assert!(matches!(
        schedule.next((anchor + 1 + 72 * 32) & CLOCK_MASK, 12),
        CentralScheduleAction::Expired
    ));
}

#[test]
fn central_work_window_respects_submission_and_supervision_across_wrap() {
    use fr802x_common::radio::{
        CLOCK_MASK,
        connection::{CentralSchedule, CentralScheduleAction, ConnectionRequest},
    };

    let mut request: ConnectionRequest =
        ConnectionRequest::decode(0x22c5, &REQUEST, [7, 8, 9, 10, 11, 0xc7]).unwrap();
    request.supervision_timeout = 72;
    let anchor = CLOCK_MASK - 6;
    let mut schedule = CentralSchedule::new(request.central_data_link_on_calendar(anchor).unwrap());
    assert_eq!(schedule.work_window_us(anchor - 30, 12), 0);
    assert!(schedule.received(anchor));
    schedule.completed();
    let next = (anchor + 96) & CLOCK_MASK;
    assert_eq!(schedule.work_window_us(anchor + 4, 12), 78 * 312);
    assert_eq!(schedule.work_window_us(next - 15, 12), 312);
    assert_eq!(schedule.work_window_us(next - 14, 12), 0);
    assert_eq!(schedule.work_window_us(next + 1, 12), 0);
    assert!(matches!(
        schedule.next(next + 1, 12),
        CentralScheduleAction::Skipped
    ));
    assert_eq!(schedule.work_window_us(next + 2, 12), 0);

    let second = schedule.next_start();
    assert!(matches!(
        schedule.next(second - 12, 12),
        CentralScheduleAction::Submit {
            restore_hop: true,
            ..
        }
    ));
    assert!(!schedule.received(second));
    schedule.completed();
    assert!(schedule.work_window_us(second + 2, 12) > 0);

    // The next slot starts twenty ticks after this last valid packet's
    // supervision expires. The grant must use the earlier deadline.
    for _ in 0..24 {
        schedule.completed();
    }
    schedule.received(second + 76);
    let expires = second + 76 + 72 * 32;
    assert_eq!(schedule.work_window_us(expires - 8, 12), 6 * 312);
    assert_eq!(schedule.work_window_us(expires, 12), 0);
}
