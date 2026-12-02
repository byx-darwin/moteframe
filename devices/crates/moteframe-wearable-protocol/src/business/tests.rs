use super::*;

#[test]
fn event_shapes_cover_all_metrics_and_capabilities() {
    let result = [42, 0, 0, 0, 2, 0, 241, 83, 101, 56, 0];
    assert_eq!(validate_event(3, 0x81, &result), Ok(()));
    for (metric, n) in [(1, 2), (2, 2), (3, 6), (4, 4), (5, 1), (6, 2)] {
        let mut e = [0; 16];
        e[4] = metric;
        assert_eq!(validate_event(3, 0x81, &e[..9 + n]), Ok(()));
        assert_eq!(validate_event(3, 0x81, &e[..8 + n]), Err(Status::Format));
    }
    assert_eq!(validate_event(3, 0x84, &[0, 0, 1, 1, 20, 0, 5, 0]), Ok(()));
    assert_eq!(
        validate_event(3, 0x84, &[0, 0, 1, 2, 20, 0, 5, 0]),
        Err(Status::Format)
    );
    assert_eq!(validate_event(1, 0x82, &[101, 0]), Err(Status::Format));
    assert_eq!(validate_event(5, 0x85, &[2]), Err(Status::Format));
    assert_eq!(validate_event(2, 0x83, &[0; 16]), Ok(()));
    assert_eq!(validate_event(1, 0x83, &[]), Err(Status::Unsupported));
}

#[test]
fn delayed_save_cannot_confirm_newer_ram_value() -> Result<(), Status> {
    let mut slot = ConfigSlot::new([0], None);
    assert_eq!(slot.verify(), Err(Status::NoData));
    slot.write([1]);
    let (ticket, data) = slot.begin_save().ok_or(Status::Unavailable)?;
    assert_eq!(data, [1]);
    slot.write([2]);
    assert!(slot.begin_save().is_none());
    slot.finish_save(ticket, Some([1]))?;
    assert_eq!(slot.verify(), Err(Status::Unavailable));
    let (new_ticket, _) = slot.begin_save().ok_or(Status::Unavailable)?;
    assert_eq!(slot.finish_save(ticket, Some([2])), Err(Status::Conflict));
    slot.finish_save(new_ticket, Some([9]))?;
    assert_eq!(slot.verify(), Err(Status::SaveFailed));
    let (retry, data) = slot.begin_save().ok_or(Status::Unavailable)?;
    slot.finish_save(retry, Some(data))?;
    assert_eq!(slot.verify(), Ok([2]));
    Ok(())
}

#[derive(Default)]
struct Phone {
    opened: u8,
    closed: u8,
}
impl NotificationSink for Phone {
    fn open(&mut self, _id: u16, _kind: u8) -> Result<(), Status> {
        self.opened += 1;
        Ok(())
    }
    fn finish(&mut self, _id: u16, fields: &NotificationFields) -> Result<(), Status> {
        assert_eq!(fields.field(4), Some("你"));
        self.closed += 1;
        Ok(())
    }
}
#[test]
fn notification_reassembly_is_idempotent_and_validates_utf8_only_at_completion()
-> Result<(), Status> {
    let mut phone = Phone::default();
    let mut msg = NotificationState::default();
    msg.open(1, 2, true, &mut phone)?;
    msg.open(1, 2, true, &mut phone)?;
    assert_eq!(msg.fragment(1, 4, 3, 0, &[0xe4]), Ok(1));
    assert_eq!(msg.fragment(1, 4, 3, 0, &[0xe4]), Ok(1));
    assert_eq!(msg.fragment(1, 4, 3, 0, &[0xef]), Err(Status::Conflict));
    assert_eq!(msg.close(1, &mut phone), Err(Status::Conflict));
    assert_eq!(msg.fragment(1, 4, 3, 1, &[0xff, 0xff]), Err(Status::Format));
    assert_eq!(msg.fragment(1, 4, 3, 0, "你".as_bytes()), Ok(3));
    msg.close(1, &mut phone)?;
    msg.close(1, &mut phone)?;
    assert_eq!((phone.opened, phone.closed), (1, 1));
    assert_eq!(msg.open(1, 2, true, &mut phone), Err(Status::Conflict));
    msg.reset();
    msg.open(1, 2, true, &mut phone)?;
    Ok(())
}

#[derive(Default)]
struct Sensor {
    owner: Option<[u8; 16]>,
    starts: u8,
    stops: u8,
}
impl MeasurementDriver for Sensor {
    fn start(&mut self, owner: [u8; 16], _metric: u8, _action: u8, _id: u32) -> Result<(), Status> {
        self.owner = Some(owner);
        self.starts += 1;
        Ok(())
    }
    fn stop(&mut self, owner: [u8; 16], _metric: u8, _id: u32) -> Result<(), Status> {
        assert_eq!(self.owner, Some(owner));
        self.stops += 1;
        Ok(())
    }
}
#[test]
fn retained_measurement_is_owned_and_idempotent_across_scoped_connections() -> Result<(), Status> {
    let owner = [9; 16];
    let other = [8; 16];
    let mut ops = MeasurementState::default();
    let mut sensor = Sensor::default();
    let mut out = [0; 16];
    ops.control(owner, 2, 1, 42, &mut sensor)?;
    ops.control(owner, 2, 1, 42, &mut sensor)?;
    assert_eq!(
        ops.control(owner, 1, 1, 42, &mut sensor),
        Err(Status::Conflict)
    );
    assert_eq!(
        ops.control(other, 2, 1, 42, &mut sensor),
        Err(Status::Unavailable)
    );
    assert_eq!(ops.query(other, 42, &mut out), Err(Status::NoData));
    ops.result(owner, 42, 1_700_000_000, &[56, 0])?;
    ops.end(owner, 42, 0)?;
    ops.control(owner, 2, 0, 42, &mut sensor)?;
    assert_eq!(ops.query(owner, 42, &mut out), Ok(9));
    assert_eq!(&out[..9], &[2, 2, 0, 0, 241, 83, 101, 56, 0]);
    assert_eq!((sensor.starts, sensor.stops), (1, 0));
    assert_eq!(
        ops.control(owner, 2, 1, 41, &mut sensor),
        Err(Status::Conflict)
    );
    Ok(())
}

struct Device {
    calls: u8,
    slot: ConfigSlot<3>,
}
impl BusinessBackend for Device {
    fn device(&mut self, r: DeviceRequest, out: &mut [u8; 16]) -> Result<usize, Status> {
        self.calls += 1;
        match r {
            DeviceRequest::AlarmSlots => {
                out[0] = 1;
                Ok(1)
            }
            DeviceRequest::Battery => {
                out[..2].copy_from_slice(&[80, 0]);
                Ok(2)
            }
            DeviceRequest::ChargeDetails => Err(Status::NoData),
            _ => Err(Status::Unsupported),
        }
    }
    fn configuration(
        &mut self,
        key: ConfigKey,
        op: ConfigOp<'_>,
        out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        if key != ConfigKey::Alarm(0) {
            return Err(Status::Unsupported);
        }
        self.slot.apply(op, out)
    }
}
#[test]
fn dispatch_checks_requests_before_access_and_uses_real_verified_config() -> Result<(), Status> {
    let mut d = Device {
        calls: 0,
        slot: ConfigSlot::new([0; 3], None),
    };
    let mut out = [0; 16];
    assert_eq!(
        handle(&mut d, &[0; 16], 1, 2, &[0], &mut out),
        Err(Status::Format)
    );
    assert_eq!(
        handle(&mut d, &[0; 16], 5, 1, &[1, 0, 1, 160, 5], &mut out),
        Err(Status::Format)
    );
    assert_eq!(d.calls, 0);
    assert_eq!(handle(&mut d, &[0; 16], 1, 2, &[], &mut out), Ok(2));
    assert_eq!(&out[..2], &[80, 0]);
    assert_eq!(
        handle(&mut d, &[0; 16], 1, 4, &[], &mut out),
        Err(Status::NoData)
    );
    assert_eq!(
        handle(&mut d, &[0; 16], 5, 1, &[0, 1], &mut out),
        Err(Status::Format)
    );
    assert_eq!(
        handle(&mut d, &[0; 16], 5, 1, &[1, 0, 1, 224, 1], &mut out),
        Ok(4)
    );
    assert_eq!(&out[..4], &[0, 1, 224, 1]);
    assert_eq!(
        handle(&mut d, &[0; 16], 5, 1, &[2, 0], &mut out),
        Err(Status::Unavailable)
    );
    let (token, val) = d.slot.begin_save().ok_or(Status::Unavailable)?;
    d.slot.finish_save(token, Some(val))?;
    assert_eq!(handle(&mut d, &[0; 16], 5, 1, &[2, 0], &mut out), Ok(4));
    assert_eq!(&out[..4], &[0, 1, 224, 1]);
    Ok(())
}

#[test]
fn calibration_ignores_disabled_fields_and_timed_measurement_respects_metric() {
    struct Calibration;
    impl BusinessBackend for Calibration {
        fn configuration(
            &mut self,
            key: ConfigKey,
            op: ConfigOp<'_>,
            out: &mut [u8; 16],
        ) -> Result<usize, Status> {
            assert_eq!(key, ConfigKey::GlucoseCalibration);
            let ConfigOp::Write(value) = op else {
                return Err(Status::Unsupported);
            };
            assert_eq!(value, &[1, 56, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out[..value.len()].copy_from_slice(value);
            Ok(value.len())
        }
    }
    let mut out = [0; 16];
    assert_eq!(
        handle(
            &mut Calibration,
            &[0; 16],
            3,
            5,
            &[1, 1, 56, 0, 18, 0, 255, 255, 255, 255, 255, 255],
            &mut out
        ),
        Ok(11)
    );
    assert_eq!(
        handle(&mut Calibration, &[0; 16], 3, 4, &[0, 2], &mut out),
        Err(Status::Unsupported)
    );
    assert_eq!(
        handle(
            &mut Calibration,
            &[0; 16],
            3,
            4,
            &[1, 1, 1, 0, 0, 0, 0, 0, 0],
            &mut out
        ),
        Err(Status::Format)
    );
}

#[test]
fn replies_fail_closed_on_bad_adapter_data() {
    struct Fault;
    impl BusinessBackend for Fault {
        fn device(&mut self, r: DeviceRequest, out: &mut [u8; 16]) -> Result<usize, Status> {
            match r {
                DeviceRequest::DeviceInfo => Ok(usize::MAX),
                DeviceRequest::Battery => {
                    out[..2].copy_from_slice(&[80, 2]);
                    Ok(2)
                }
                DeviceRequest::Latest { .. } => {
                    out[..6].copy_from_slice(&[5, 0, 0, 0, 0, 101]);
                    Ok(6)
                }
                _ => Err(Status::Unsupported),
            }
        }
    }
    let mut out = [77; 16];
    for (g, c, args) in [(1, 1, &[][..]), (1, 2, &[][..]), (3, 2, &[5][..])] {
        assert_eq!(
            handle(&mut Fault, &[0; 16], g, c, args, &mut out),
            Err(Status::Unavailable)
        );
        assert_eq!(out, [77; 16]);
    }
}

#[test]
fn authenticated_dispatch_scopes_queries_to_the_requesting_installation() -> Result<(), Status> {
    #[derive(Default)]
    struct Monitor {
        state: MeasurementState,
        driver: Sensor,
    }
    impl BusinessBackend for Monitor {
        fn measurement(&mut self) -> Result<MeasurementPort<'_>, Status> {
            Ok(MeasurementPort {
                state: &mut self.state,
                driver: &mut self.driver,
            })
        }
    }
    let mut m = Monitor::default();
    let mut out = [0; 16];
    let alice = [11; 16];
    let bob = [12; 16];
    assert_eq!(
        handle(&mut m, &alice, 3, 1, &[2, 1, 42, 0, 0, 0], &mut out),
        Ok(4)
    );
    assert_eq!(m.driver.owner, Some(alice));
    m.state
        .result(m.driver.owner.ok_or(Status::NoData)?, 42, 99, &[56, 0])?;
    m.state.end(alice, 42, 0)?;
    assert_eq!(
        handle(&mut m, &bob, 3, 3, &[42, 0, 0, 0], &mut out),
        Err(Status::NoData)
    );
    assert_eq!(
        handle(&mut m, &alice, 3, 3, &[42, 0, 0, 0], &mut out),
        Ok(9)
    );
    assert_eq!(&out[..9], &[2, 2, 0, 99, 0, 0, 0, 56, 0]);
    Ok(())
}

#[test]
fn sport_checks_mode_and_summary_represents_long_workouts() -> Result<(), Status> {
    let mut state = SportState::default();
    state = state.transition(1, 3)?;
    assert_eq!(state.wire(), [1, 3]);
    assert_eq!(state.transition(2, 1), Err(Status::Conflict));
    state = state.transition(2, 3)?;
    assert_eq!(state.wire(), [2, 3]);
    state = state.transition(3, 3)?;
    assert_eq!(state.wire(), [1, 3]);
    state = state.transition(0, 3)?;
    assert_eq!(state.wire(), [0, 3]);
    assert_eq!(state.transition(0, 3), Err(Status::Conflict));
    let record = ExerciseSummary {
        mode: 3,
        start_utc: 10,
        duration_seconds: 100_000,
        steps: 20,
        metres: 0x01_02_03,
        kilocalories: 40,
    };
    assert_eq!(
        record.compact()?,
        [3, 10, 0, 0, 0, 255, 255, 20, 0, 0, 0, 3, 2, 1, 40, 0]
    );
    Ok(())
}

#[test]
fn sleep_statistics_clip_to_window_and_floor_after_summing() -> Result<(), Status> {
    let mut totals = SleepWindow::new(100, 400)?;
    totals.add(0, 160, 1)?;
    totals.add(160, 210, 2)?;
    totals.add(210, 240, 2)?;
    totals.add(240, 290, 4)?;
    totals.add(290, 350, 3)?;
    totals.add(350, 900, 5)?;
    assert_eq!(totals.minutes()?, [3, 1, 1, 1, 0]); // 190 seconds of sleep, 50 seconds of REM.
    Ok(())
}

#[test]
fn success_reply_layouts_match_the_published_frames() {
    let cases: &[(u8, u8, &[u8], &[u8])] = &[
        (1, 2, &[], &[80, 0]),
        (1, 3, &[0, 241, 83, 101, 224, 1], &[0, 241, 83, 101, 224, 1]),
        (2, 3, &[1, 0], &[1, 0]),
        (3, 1, &[2, 1, 42, 0, 0, 0], &[42, 0, 0, 0]),
        (3, 3, &[42, 0, 0, 0], &[2, 3, 2]),
        (3, 3, &[42, 0, 0, 0], &[2, 2, 0, 0, 241, 83, 101, 56, 0]),
        (3, 4, &[0, 1], &[1, 1, 30, 0, 0, 0, 0, 0]),
        (3, 8, &[1], &[]),
        (
            4,
            1,
            &[1, 0, 0, 0, 0, 0, 0, 0, 0],
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        ),
        (4, 2, &[0, 0, 0, 0, 3, 0, 0, 0], &[1, 0, 0, 0, 6, 0]),
        (4, 3, &[1, 0, 0, 0, 0, 0], &[]),
        (4, 4, &[0, 0, 0, 0, 3, 0, 0, 0, 244], &[2, 3, 0, 0, 0]),
        (5, 1, &[2, 0], &[0, 1, 224, 1]),
        (5, 5, &[1], &[1]),
        (5, 0x10, &[1, 0, 2], &[]),
        (5, 0x11, &[1, 0, 4, 15, 0, 0, 0, 65], &[12, 0]),
        (5, 0x12, &[1, 0], &[]),
    ];
    for &(group, cmd, req, data) in cases {
        assert_eq!(
            validate_reply(group, cmd, req, data),
            Ok(()),
            "{group}/{cmd}"
        );
    }
}
#[test]
fn success_reply_rejects_wrong_selector_measurement_and_bounds() {
    let cases: &[(u8, u8, &[u8], &[u8])] = &[
        (1, 2, &[], &[]),
        (1, 2, &[], &[101, 0]),
        (2, 3, &[1, 0], &[1, 2]),
        (3, 1, &[2, 1, 42, 0, 0, 0], &[43, 0, 0, 0]),
        (3, 3, &[42, 0, 0, 0], &[2, 3, 2, 0]),
        (3, 3, &[42, 0, 0, 0], &[2, 2, 2, 0, 241, 83, 101, 56, 0]),
        (3, 3, &[42, 0, 0, 0], &[2, 2, 0, 0, 241, 83, 101, 56]),
        (3, 3, &[], &[0, 2]),
        (3, 4, &[0, 1], &[4, 1, 30, 0, 0, 0, 0, 0]),
        (
            4,
            1,
            &[1, 0, 0, 0, 0, 0, 0, 0, 0],
            &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0],
        ),
        (4, 2, &[2, 0, 0, 0, 3, 0, 0, 0], &[2, 0, 0, 0, 6, 0]),
        (4, 2, &[0, 0, 0, 0, 3, 0, 0, 0], &[1, 0, 0, 0, 0, 0]),
        (4, 4, &[0, 0, 0, 0, 3, 0, 0, 0, 244], &[3, 2, 0, 0, 0]),
        (5, 1, &[2, 0], &[1, 1, 224, 1]),
        (5, 4, &[1, 1], &[0]),
        (5, 0x11, &[1, 0, 4, 15, 0, 0, 0, 65], &[16, 0]),
    ];
    for &(g, c, q, r) in cases {
        assert_eq!(validate_reply(g, c, q, r), Err(Status::Format), "{g}/{c}");
    }
}

#[test]
fn notification_open_obeys_the_live_type_mask_without_breaking_assembly() -> Result<(), Status> {
    #[derive(Default)]
    struct Alerts {
        opened: Option<(u16, u8)>,
        finished: Option<u16>,
    }
    impl NotificationSink for Alerts {
        fn open(&mut self, id: u16, kind: u8) -> Result<(), Status> {
            self.opened = Some((id, kind));
            Ok(())
        }
        fn finish(&mut self, id: u16, _fields: &NotificationFields) -> Result<(), Status> {
            self.finished = Some(id);
            Ok(())
        }
    }
    struct Board {
        settings: ConfigSlot<1>,
        messages: NotificationState,
        alerts: Alerts,
    }
    impl BusinessBackend for Board {
        fn configuration(
            &mut self,
            key: ConfigKey,
            operation: ConfigOp<'_>,
            out: &mut [u8; 16],
        ) -> Result<usize, Status> {
            if key != ConfigKey::NotificationMask {
                return Err(Status::Unsupported);
            }
            self.settings.apply(operation, out)
        }
        fn notifications(
            &mut self,
        ) -> Result<(&mut NotificationState, &mut dyn NotificationSink), Status> {
            Ok((&mut self.messages, &mut self.alerts))
        }
    }
    let mut b = Board {
        settings: ConfigSlot::new([7], Some([7])),
        messages: NotificationState::default(),
        alerts: Alerts::default(),
    };
    let mut out = [0; 16];
    let owner = [1; 16];
    handle(&mut b, &owner, 5, 0x13, &[1, 0], &mut out)?;
    for kind in 0..=2 {
        let id = kind + 1;
        handle(&mut b, &owner, 5, 0x10, &[id, 0, kind], &mut out)?;
        assert_eq!(
            handle(
                &mut b,
                &owner,
                5,
                0x11,
                &[id, 0, 4, 2, 0, 0, 0, 65],
                &mut out
            ),
            Ok(2)
        );
        assert_eq!(&out[..2], &[1, 0]);
        assert_eq!(
            handle(&mut b, &owner, 5, 0x12, &[id, 0], &mut out),
            Err(Status::Conflict)
        );
        handle(
            &mut b,
            &owner,
            5,
            0x11,
            &[id, 0, 4, 2, 0, 1, 0, 66],
            &mut out,
        )?;
        handle(&mut b, &owner, 5, 0x12, &[id, 0], &mut out)?;
        assert_eq!(b.alerts.opened, None);
        assert_eq!(b.alerts.finished, None);
    }
    let mut id = 4;
    for enabled_kind in 0..=2 {
        handle(&mut b, &owner, 5, 0x13, &[1, 1 << enabled_kind], &mut out)?;
        for kind in 0..=2 {
            b.alerts = Alerts::default();
            handle(&mut b, &owner, 5, 0x10, &[id, 0, kind], &mut out)?;
            handle(&mut b, &owner, 5, 0x12, &[id, 0], &mut out)?;
            assert_eq!(
                b.alerts.opened,
                (kind == enabled_kind).then_some((u16::from(id), kind))
            );
            assert_eq!(
                b.alerts.finished,
                (kind == enabled_kind).then_some(u16::from(id))
            );
            id += 1;
        }
    }
    Ok(())
}
