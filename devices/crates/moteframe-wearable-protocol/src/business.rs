//! Authenticated wearable-basic revision 2 application commands.
//!
//! Keep the notification assembler per BLE connection and the measurement
//! slot at device lifetime. Pass the session's authenticated installation
//! identifier when dispatching each request. The control session owns framing, authentication,
//! subscription gating, and the separately authorized factory commands.
use crate::Status;
#[path = "business/response.rs"]
mod response;
pub use response::validate_reply;

#[path = "business/activity.rs"]
mod activity;
pub use activity::{ExerciseSummary, SleepWindow, SportState};
#[path = "business/config.rs"]
mod config;
#[path = "business/measurement.rs"]
mod measurement;
#[path = "business/message.rs"]
mod message;
pub use config::ConfigSlot;
pub use measurement::{MeasurementDriver, MeasurementPort, MeasurementState};
pub use message::{NotificationFields, NotificationSink, NotificationState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// One product operation with checked little-endian request parameters.
pub enum DeviceRequest {
    /// Product ID, semantic version bytes and 6-byte advertised product address.
    DeviceInfo,
    /// Current percentage and charger attachment flag.
    Battery,
    /// Set the clock and return the adopted UTC and signed offset.
    SetTime {
        /// Unix timestamp in seconds.
        utc: u32,
        /// Signed local time offset in minutes.
        offset_minutes: i16,
    },
    /// Age in seconds and full-charge flag of the latest charge completion.
    ChargeDetails,
    /// Steps, metres and kilocalories for the current local day.
    Today,
    /// Change the state of the exercise in the supplied mode.
    ControlSport {
        /// 0 end, 1 start, 2 pause or 3 resume.
        action: u8,
        /// Registered product exercise mode.
        mode: u8,
    },
    /// Current exercise state and mode.
    SportStatus,
    /// Compact summary of the active exercise.
    SportSummary,
    /// Latest successful value for a metric, including its UTC timestamp.
    Latest {
        /// Metric number from 1 to 6.
        metric: u8,
    },
    /// Most recent sleep segment, including an open-ended segment.
    LatestSleep,
    /// Sleep durations within a half-open UTC window.
    SleepSummary {
        /// Inclusive beginning in UTC seconds.
        start: u32,
        /// Exclusive end in UTC seconds.
        end: u32,
    },
    /// Set the device locator to a specific state.
    FindDevice {
        /// Requested locator state.
        enabled: bool,
    },
    /// Phone acknowledgement of the most recent locator event.
    FindPhoneFeedback {
        /// Requested locator state.
        enabled: bool,
        /// Whether the phone carried out the request.
        executed: bool,
    },
    /// Number of supported alarm slots.
    AlarmSlots,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// A single configuration item, including its selector where applicable.
pub enum ConfigKey {
    /// One of the four goal types (1–4).
    Goal(u8),
    /// Schedule for heart rate (1), oxygen saturation (4) or HRV (6).
    TimedMeasurement(u8),
    /// Enable mask, before/after meal calibration and mealtimes.
    GlucoseCalibration,
    /// One zero-based alarm slot.
    Alarm(u8),
    /// Sedentary reminder, quiet period and step threshold.
    Sedentary,
    /// Device-wide quiet period.
    DoNotDisturb,
    /// Vibration switch.
    Vibration,
    /// Delay and enable flag for the disconnect alert.
    DisconnectAlert,
    /// Which incoming call, text and app message types can alert.
    NotificationMask,
}
#[derive(Clone, Copy, PartialEq, Eq)]
/// Atomic operation on the selected configuration item.
pub enum ConfigOp<'a> {
    /// Read the value currently in effect.
    Read,
    /// Apply the complete validated value to RAM.
    Write(&'a [u8]),
    /// Confirm that the current value matches the committed readback.
    Verify,
}

impl core::fmt::Debug for ConfigOp<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Read => f.write_str("Read"),
            Self::Verify => f.write_str("Verify"),
            Self::Write(v) => f
                .debug_struct("Write")
                .field("length", &v.len())
                .finish_non_exhaustive(),
        }
    }
}

/// Hardware and storage access for one authenticated installation. Unimplemented
/// capabilities return 05. Replies to device requests contain only their documented
/// little-endian data bytes. Return `NoData` if a requested sample/record is absent.
/// The dispatcher validates all replies before exposing them to the caller.
pub trait BusinessBackend {
    /// Sport controls must apply to the requested mode, atomically with the current
    /// sport state. The find-device setter must accept repeated requests for the
    /// same setting. Return time/settings actually adopted by the product.
    ///
    /// # Errors
    /// Return the product status, including `NoData` for an absent reading or `Unsupported` for a missing capability.
    fn device(&mut self, _request: DeviceRequest, _out: &mut [u8; 16]) -> Result<usize, Status> {
        Err(Status::Unsupported)
    }
    /// Return the value bytes only. The dispatcher adds type/slot selectors.
    /// Verify must compare with durable readback under the item's synchronization.
    /// `ConfigSlot` implements the delayed persistence and readback rules.
    ///
    /// # Errors
    /// Return the storage status for this item. A pending commit is `Unavailable`, a failed commit is `SaveFailed`.
    fn configuration(
        &mut self,
        _key: ConfigKey,
        _op: ConfigOp<'_>,
        _out: &mut [u8; 16],
    ) -> Result<usize, Status> {
        Err(Status::Unsupported)
    }
    /// Borrow the shared device measurement slot and its physical driver.
    ///
    /// # Errors
    /// Return `Unsupported` if manual measurements are unavailable on the product.
    fn measurement(&mut self) -> Result<MeasurementPort<'_>, Status> {
        Err(Status::Unsupported)
    }
    /// Provide the assembler for this connection and the product notification sink.
    /// On disconnect, drop the assembler or call `NotificationState::reset`.
    ///
    /// # Errors
    /// Return `Unsupported` when the product cannot deliver notifications.
    fn notifications(
        &mut self,
    ) -> Result<(&mut NotificationState, &mut dyn NotificationSink), Status> {
        Err(Status::Unsupported)
    }
}

fn u16_at(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}
fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}
fn check(ok: bool) -> Result<(), Status> {
    if ok { Ok(()) } else { Err(Status::Format) }
}

/// Raw metric value width excluding the UTC and metric selector.
#[must_use]
pub const fn metric_len(metric: u8) -> Option<usize> {
    match metric {
        1 | 2 | 6 => Some(2),
        3 => Some(6),
        4 => Some(4),
        5 => Some(1),
        _ => None,
    }
}
pub(crate) fn valid_value(metric: u8, value: &[u8]) -> bool {
    metric_len(metric) == Some(value.len())
        && match metric {
            4 => u16_at(value, 0) <= 1000,
            5 => value[0] <= 100,
            _ => true,
        }
}
/// Validate an event payload before packing it. 03/84 requires the factory
/// data channel, and installation ownership of manual 03/81–83 is checked by
/// the session that delivers the event.
///
/// # Errors
/// Returns `Format` for invalid lengths or field values and `Unsupported` for an unknown event.
pub fn validate_event(group: u8, cmd: u8, p: &[u8]) -> Result<(), Status> {
    check(match (group, cmd) {
        (1, 0x82) => p.len() == 2 && p[0] <= 100 && p[1] <= 1,
        (2, 0x81) => p.len() == 10,
        (2, 0x82) => p.len() == 9,
        (2, 0x83) => p.len() == 16,
        (3, 0x81) => p.len() >= 9 && valid_value(p[4], &p[9..]),
        (3, 0x82) => p.len() == 6 && metric_len(p[4]).is_some() && p[5] <= 3,
        (3, 0x83) => p.len() == 9 && p[8] <= 100,
        (3, 0x84) => {
            p.len() >= 3
                && p.len() <= 241
                && p[2] != 0
                && p.len() == 3 + 5 * usize::from(p[2])
                && p[3..].as_chunks::<5>().0.iter().all(|s| s[0] <= 1)
        }
        (5, 0x85) => p.len() == 1 && p[0] <= 1,
        _ => return Err(Status::Unsupported),
    })
}

impl ConfigKey {
    fn for_command(group: u8, cmd: u8, args: &[u8]) -> Result<Option<Self>, Status> {
        let selector = || args.get(1).copied().ok_or(Status::Format);
        Ok(Some(match (group, cmd) {
            (2, 2) => {
                let id = selector()?;
                check((1..=4).contains(&id))?;
                Self::Goal(id)
            }
            (3, 4) => {
                let m = selector()?;
                check(metric_len(m).is_some())?;
                if !matches!(m, 1 | 4 | 6) {
                    return Err(Status::Unsupported);
                }
                Self::TimedMeasurement(m)
            }
            (3, 5) => Self::GlucoseCalibration,
            (5, 1) => Self::Alarm(selector()?),
            (5, 2) => Self::Sedentary,
            (5, 3) => Self::DoNotDisturb,
            (5, 4) => Self::Vibration,
            (5, 7) => Self::DisconnectAlert,
            (5, 0x13) => Self::NotificationMask,
            _ => return Ok(None),
        }))
    }
    fn selector(self) -> Option<u8> {
        match self {
            Self::Goal(id) | Self::TimedMeasurement(id) | Self::Alarm(id) => Some(id),
            _ => None,
        }
    }
    fn len(self) -> usize {
        match self {
            Self::Goal(_) => 4,
            Self::TimedMeasurement(_) => 7,
            Self::GlucoseCalibration => 11,
            Self::Alarm(_) | Self::DisconnectAlert => 3,
            Self::Sedentary => 14,
            Self::DoNotDisturb => 5,
            Self::Vibration | Self::NotificationMask => 1,
        }
    }
    fn valid(self, v: &[u8]) -> bool {
        if v.len() != self.len() {
            return false;
        }
        let minute = |i| u16_at(v, i) < 1440;
        let interval = || v[0] <= 1 && (v[0] == 0 || u16_at(v, 1) > 0);
        match self {
            Self::Goal(_) => true,
            Self::TimedMeasurement(_) => interval() && minute(3) && minute(5),
            Self::GlucoseCalibration => {
                v[0] & !7 == 0
                    && (v[0] & 1 != 0 || u16_at(v, 1) == 0)
                    && (v[0] & 2 != 0 || u16_at(v, 3) == 0)
                    && if v[0] & 4 == 0 {
                        v[5..].iter().all(|&byte| byte == 0)
                    } else {
                        minute(5) && minute(7) && minute(9)
                    }
            }
            Self::Alarm(_) => v[0] <= 2 && minute(1),
            Self::Sedentary => {
                interval() && minute(3) && minute(5) && v[7] <= 1 && minute(8) && minute(10)
            }
            Self::DoNotDisturb => v[0] <= 1 && minute(1) && minute(3),
            Self::Vibration | Self::DisconnectAlert => v[0] <= 1,
            Self::NotificationMask => v[0] & !7 == 0,
        }
    }
}

fn config_operation<'a>(
    key: ConfigKey,
    args: &[u8],
    value: &'a mut [u8; 16],
) -> Result<ConfigOp<'a>, Status> {
    let selector = key.selector();
    let start = 1 + usize::from(selector.is_some());
    let code = *args.first().ok_or(Status::Format)?;
    let fields = args.get(start..).ok_or(Status::Format)?;
    Ok(match code {
        0 | 2 if fields.is_empty() => {
            if code == 0 {
                ConfigOp::Read
            } else {
                ConfigOp::Verify
            }
        }
        1 if fields.len() == key.len() => {
            let v = &mut value[..fields.len()];
            v.copy_from_slice(fields);
            if key == ConfigKey::GlucoseCalibration {
                if v[0] & 1 == 0 {
                    v[1..3].fill(0);
                }
                if v[0] & 2 == 0 {
                    v[3..5].fill(0);
                }
                if v[0] & 4 == 0 {
                    v[5..11].fill(0);
                }
            }
            check(key.valid(v))?;
            ConfigOp::Write(v)
        }
        _ => return Err(Status::Format),
    })
}

fn config_request<B: BusinessBackend>(
    backend: &mut B,
    key: ConfigKey,
    args: &[u8],
    out: &mut [u8; 16],
) -> Result<usize, Status> {
    let selector = key.selector();
    let mut value = [0; 16];
    let op = config_operation(key, args, &mut value)?;
    let mut answer = [0; 16];
    if let ConfigKey::Alarm(slot) = key {
        let n = backend.device(DeviceRequest::AlarmSlots, &mut answer)?;
        if n != 1 {
            return Err(Status::Unavailable);
        }
        check(slot < answer[0])?;
    }
    let n = backend.configuration(key, op, &mut answer)?;
    let result = answer.get(..n).ok_or(Status::Unavailable)?;
    if !key.valid(result) || matches!(op,ConfigOp::Write(expected) if result!=expected) {
        return Err(Status::Unavailable);
    }
    let prefix = usize::from(selector.is_some());
    if let Some(id) = selector {
        out[0] = id;
    }
    out[prefix..prefix + n].copy_from_slice(result);
    Ok(prefix + n)
}

fn device_request(group: u8, cmd: u8, args: &[u8]) -> Result<DeviceRequest, Status> {
    use DeviceRequest::{
        AlarmSlots, Battery, ChargeDetails, ControlSport, DeviceInfo, FindDevice,
        FindPhoneFeedback, Latest, LatestSleep, SetTime, SleepSummary, SportStatus, SportSummary,
        Today,
    };
    Ok(match (group, cmd) {
        (1, 1 | 2 | 4) | (2, 1 | 4 | 5) | (3, 6) | (5, 8) => {
            check(args.is_empty())?;
            match (group, cmd) {
                (1, 1) => DeviceInfo,
                (1, 2) => Battery,
                (1, 4) => ChargeDetails,
                (2, 1) => Today,
                (2, 4) => SportStatus,
                (2, 5) => SportSummary,
                (3, 6) => LatestSleep,
                _ => AlarmSlots,
            }
        }
        (1, 3) => {
            check(args.len() == 6)?;
            SetTime {
                utc: u32_at(args, 0),
                offset_minutes: i16::from_le_bytes([args[4], args[5]]),
            }
        }
        (2, 3) => {
            check(args.len() == 2 && args[0] <= 3)?;
            ControlSport {
                action: args[0],
                mode: args[1],
            }
        }
        (3, 2) => {
            check(args.len() == 1 && metric_len(args[0]).is_some())?;
            Latest { metric: args[0] }
        }
        (3, 7) => {
            check(args.len() == 8 && u32_at(args, 0) < u32_at(args, 4))?;
            SleepSummary {
                start: u32_at(args, 0),
                end: u32_at(args, 4),
            }
        }
        (5, 5) => {
            check(args.len() == 1 && args[0] <= 1)?;
            FindDevice {
                enabled: args[0] != 0,
            }
        }
        (5, 6) => {
            check(args.len() == 2 && args[0] <= 1 && args[1] <= 1)?;
            FindPhoneFeedback {
                enabled: args[0] != 0,
                executed: args[1] == 0,
            }
        }
        _ => return Err(Status::Unsupported),
    })
}
fn valid_reply(request: DeviceRequest, p: &[u8]) -> bool {
    use DeviceRequest::{
        AlarmSlots, Battery, ChargeDetails, ControlSport, DeviceInfo, FindDevice,
        FindPhoneFeedback, Latest, LatestSleep, SetTime, SleepSummary, SportStatus, SportSummary,
        Today,
    };
    match request {
        DeviceInfo => p.len() == 11,
        Battery => validate_event(1, 0x82, p).is_ok(),
        SetTime { .. } => p.len() == 6,
        ChargeDetails => p.len() == 5 && p[4] <= 1,
        Today | SleepSummary { .. } => p.len() == 10,
        SportStatus => p.len() == 2 && p[0] <= 2,
        ControlSport { action, mode } => {
            p.len() == 2
                && p[0]
                    == match action {
                        0 => 0,
                        2 => 2,
                        _ => 1,
                    }
                && (action == 0 || p[1] == mode)
        }
        SportSummary => p.len() == 16,
        Latest { metric } => p.len() >= 5 && p[0] == metric && valid_value(metric, &p[5..]),
        LatestSleep => {
            p.len() == 9
                && (1..=5).contains(&p[8])
                && (u32_at(p, 4) == 0 || u32_at(p, 0) <= u32_at(p, 4))
        }
        FindDevice { enabled } => p == [u8::from(enabled)],
        FindPhoneFeedback { .. } => p.is_empty(),
        AlarmSlots => p.len() == 1,
    }
}

fn measurement_request<B: BusinessBackend>(
    backend: &mut B,
    installation: &[u8; 16],
    cmd: u8,
    args: &[u8],
    out: &mut [u8; 16],
) -> Result<usize, Status> {
    match (cmd, args) {
        (1, [metric, action, a, b, c, d]) => {
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            check(id != 0 && metric_len(*metric).is_some() && *action <= 2)?;
            let port = backend.measurement()?;
            port.state
                .control(*installation, *metric, *action, id, port.driver)?;
            out[..4].copy_from_slice(&id.to_le_bytes());
            Ok(4)
        }
        (3, []) => {
            let port = backend.measurement()?;
            out[..2].copy_from_slice(&port.state.activity());
            Ok(2)
        }
        (3, [a, b, c, d]) => {
            let id = u32::from_le_bytes([*a, *b, *c, *d]);
            check(id != 0)?;
            let port = backend.measurement()?;
            port.state.query(*installation, id, out)
        }
        _ => Err(Status::Format),
    }
}

fn message_request<B: BusinessBackend>(
    backend: &mut B,
    cmd: u8,
    args: &[u8],
    out: &mut [u8; 16],
) -> Result<usize, Status> {
    check(args.len() >= 2)?;
    let id = u16_at(args, 0);
    check(id != 0)?;
    match cmd {
        0x10 => {
            check(args.len() == 3 && args[2] <= 2)?;
            let kind = args[2];
            if !backend.notifications()?.0.needs_open(id, kind)? {
                return Ok(0);
            }
            let mut mask = [0; 16];
            config_request(backend, ConfigKey::NotificationMask, &[0], &mut mask)?;
            let enabled = mask[0] & (1 << kind) != 0;
            let (state, sink) = backend.notifications()?;
            state.open(id, kind, enabled, sink)?;
            Ok(0)
        }
        0x11 => {
            check((8..=17).contains(&args.len()))?;
            let (field, total, offset) = (args[2], u16_at(args, 3), u16_at(args, 5));
            message::check_fragment(id, field, total, offset, &args[7..])?;
            let (state, _) = backend.notifications()?;
            let next = state.fragment(id, field, total, offset, &args[7..])?;
            out[..2].copy_from_slice(&next.to_le_bytes());
            Ok(2)
        }
        0x12 => {
            check(args.len() == 2)?;
            let (state, sink) = backend.notifications()?;
            state.close(id, sink)?;
            Ok(0)
        }
        _ => Err(Status::Unsupported),
    }
}

/// Execute an authenticated ordinary control request and write only the successful
/// reply data. Error responses carry only the status in the framing layer.
/// Pass the installation identifier held by the authenticated control session.
///
/// # Errors
/// Returns the wire status appropriate to an invalid request, a rejected operation, or unavailable product data.
pub(crate) fn handle<B: BusinessBackend>(
    backend: &mut B,
    installation: &[u8; 16],
    group: u8,
    cmd: u8,
    args: &[u8],
    out: &mut [u8; 16],
) -> Result<usize, Status> {
    if let Some(key) = ConfigKey::for_command(group, cmd, args)? {
        return config_request(backend, key, args, out);
    }
    match (group, cmd) {
        (3, 1 | 3) => measurement_request(backend, installation, cmd, args, out),
        (5, 0x10..=0x12) => message_request(backend, cmd, args, out),
        _ => {
            let request = device_request(group, cmd, args)?;
            let mut answer = [0; 16];
            let n = backend.device(request, &mut answer)?;
            let payload = answer.get(..n).ok_or(Status::Unavailable)?;
            if !valid_reply(request, payload) {
                return Err(Status::Unavailable);
            }
            out[..n].copy_from_slice(payload);
            Ok(n)
        }
    }
}
#[cfg(test)]
#[path = "business/tests.rs"]
mod tests;
