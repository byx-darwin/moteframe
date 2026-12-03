//! Match a successful reply to the exact command and parameters still in flight.
use super::{
    ConfigKey, ConfigOp, Status, check, config_operation, device_request, message, metric_len,
    u16_at, u32_at, valid_reply, valid_value,
};

/// Check successful 01–05 reply data against the original request parameters.
/// Both slices exclude the group, command and CRC; data also excludes status.
/// History callers additionally validate record width against their open query.
/// A saved-value verification reply can then be compared with the user's target.
///
/// # Errors
/// Returns `Format` for malformed or mismatched fields and `Unsupported` for
/// unknown commands or unsupported metric configurations.
pub fn validate_reply(group: u8, cmd: u8, request: &[u8], data: &[u8]) -> Result<(), Status> {
    if let Some(key) = ConfigKey::for_command(group, cmd, request)? {
        let mut value = [0; 16];
        let op = config_operation(key, request, &mut value)?;
        let fields = if let Some(id) = key.selector() {
            data.strip_prefix(&[id]).ok_or(Status::Format)?
        } else {
            data
        };
        check(key.valid(fields))?;
        return if let ConfigOp::Write(expected) = op {
            check(fields == expected)
        } else {
            Ok(())
        };
    }
    match (group, cmd) {
        (3, 1) => check(
            request.len() == 6
                && metric_len(request[0]).is_some()
                && request[1] <= 2
                && u32_at(request, 2) != 0
                && data == &request[2..],
        ),
        (3, 3) => measurement_status(request, data),
        (3, 8) => check(matches!(request, [0 | 1]) && data.is_empty()),
        (4, _) => history_reply(cmd, request, data),
        (5, 0x10..=0x12) => notification_reply(cmd, request, data),
        _ => check(valid_reply(device_request(group, cmd, request)?, data)),
    }
}
fn measurement_status(request: &[u8], data: &[u8]) -> Result<(), Status> {
    if request.is_empty() {
        return check(matches!(data, [0, 0] | [1..=6, 1 | 2]));
    }
    check(request.len() == 4 && u32_at(request, 0) != 0)?;
    let [metric, status, reason, rest @ ..] = data else {
        return Err(Status::Format);
    };
    check(metric_len(*metric).is_some())?;
    check(match (*status, *reason) {
        (1, 0) | (3, 2 | 3) | (4, 1) => rest.is_empty(),
        (2, 0) => rest.len() >= 4 && valid_value(*metric, &rest[4..]),
        _ => false,
    })
}
fn notification_reply(cmd: u8, request: &[u8], data: &[u8]) -> Result<(), Status> {
    check(request.len() >= 2 && u16_at(request, 0) != 0)?;
    match cmd {
        0x10 => check(request.len() == 3 && request[2] <= 2 && data.is_empty()),
        0x11 => {
            check((8..=17).contains(&request.len()) && data.len() == 2)?;
            let total = u16_at(request, 3);
            let offset = u16_at(request, 5);
            let fragment = &request[7..];
            message::check_fragment(u16_at(request, 0), request[2], total, offset, fragment)?;
            let next = u16_at(data, 0);
            check(next <= total && usize::from(next) >= usize::from(offset) + fragment.len())
        }
        0x12 => check(request.len() == 2 && data.is_empty()),
        _ => Err(Status::Unsupported),
    }
}
fn history_reply(cmd: u8, request: &[u8], data: &[u8]) -> Result<(), Status> {
    match cmd {
        1 => {
            check(
                request.len() == 9
                    && crate::history::HistoryKind::try_from(request[0]).is_ok()
                    && data.len() == 12,
            )?;
            let (start, end) = (u32_at(request, 1), u32_at(request, 5));
            let (high, count) = (u32_at(data, 4), u32_at(data, 8));
            check(
                ((start == 0 && end == 0) || start < end)
                    && (high == 0) == (count == 0)
                    && count <= high,
            )
        }
        2 => {
            check(request.len() == 8 && data.len() == 6)?;
            let (cursor, high) = (u32_at(request, 0), u32_at(request, 4));
            let (id, len) = (u32_at(data, 0), u16_at(data, 4));
            check(
                cursor <= high
                    && ((id == 0 && len == 0)
                        || (cursor < id
                            && id <= high
                            && matches!(len, 5 | 6 | 8 | 9 | 10 | 14 | 19))),
            )
        }
        3 => check(
            request.len() == 6
                && u32_at(request, 0) != 0
                && u16_at(request, 4) < 19
                && data.is_empty(),
        ),
        4 => {
            check(request.len() == 9 && data.len() == 5 && (20..=244).contains(&request[8]))?;
            let (cursor, high) = (u32_at(request, 0), u32_at(request, 4));
            let n = data[0];
            let last = u32_at(data, 1);
            // Even the shortest rev2 history record requires 9 B including its number.
            let cap = usize::from(request[8]);
            check(
                cursor <= high
                    && cap >= 23
                    && ((n == 0 && last == 0)
                        || (n > 0
                            && cursor < last
                            && last <= high
                            && u32::from(n) <= last - cursor
                            && 5 + usize::from(n) * 9 <= cap)),
            )
        }
        _ => Err(Status::Unsupported),
    }
}
