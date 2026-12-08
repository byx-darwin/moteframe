"""Check FR8029DP BLE echo and optional panel timing in the same run."""

import argparse
import json
from pathlib import Path
import re
import struct
import sys


ROUND_EVENTS = (
    "connected", "subscription", "disconnect_requested", "disconnected", "echo_round_verified",
)
OBSERVATIONS = ("advertising starts", "connections", "writes", "Notify ACKs", "disconnections")
DISPLAY_OPERATIONS = ("full_refresh", "partial_refresh", "touch_to_visible", "wake_to_first_frame")


def read_mac_log(path, profile, rounds, writes_per_round, *, display_clock, legacy_display,
                 max_write_gap_us=None):
    if max_write_gap_us is not None:
        if max_write_gap_us <= 0 or writes_per_round < 2:
            raise ValueError("write cadence needs a positive limit and at least two writes per round")
        # Include load-window checks even when cadence is requested without a display capture.
        display_clock = display_clock or "mac_uptime_ns"
    run_id = None
    complete = False
    actual = []
    load_edges = {}
    echo_windows = {}
    previous_time = 0
    longest_exchange = 0
    longest_write_gap_ns = 0
    verified_writes = rounds * writes_per_round
    with path.open(encoding="utf-8") as source:
        for line_no, line in enumerate(source, 1):
            record = json.loads(line)
            event = record.get("event") if isinstance(record, dict) else None
            if not isinstance(event, str):
                raise ValueError(f"Mac log line {line_no} has no event")
            if event == "authorization" and line_no == 1:
                if type(record.get("value")) is not int or record["value"] != 3:
                    raise ValueError("Mac Bluetooth authorization is not allowedAlways")
                continue
            if event == "bluetooth_state":
                continue
            if complete:
                raise ValueError("Mac log contains another run or events after complete")
            if event in ("failed", "connect_failed"):
                raise ValueError(f"Mac logged {event} on line {line_no}")
            identity = record.get("run_id")
            if not isinstance(identity, str) or not re.fullmatch("[0-9a-f]{16}", identity):
                raise ValueError(f"Mac log line {line_no} has an invalid run ID")
            if run_id is None:
                run_id = identity
            if identity != run_id:
                raise ValueError(f"Mac run ID changed on line {line_no}")
            if record.get("name") != profile:
                raise ValueError(f"Mac profile on line {line_no} differs from {profile}")
            number = record.get("round")
            if type(number) is not int or not 1 <= number <= rounds:
                raise ValueError(f"Mac round on line {line_no} is outside the requested range")
            if display_clock is not None:
                timestamp = record.get(display_clock)
                if type(timestamp) is not int or timestamp < previous_time:
                    raise ValueError(f"Mac {display_clock} is missing, invalid or out of order on line {line_no}")
                previous_time = timestamp
                if event in ("subscription", "disconnect_requested"):
                    load_edges[number, event] = timestamp
            if event in ROUND_EVENTS:
                actual.append((number, event))
            if event == "subscription" and record.get("enabled") is not True:
                raise ValueError(f"Mac subscription was not enabled in round {number}")
            if event in ("subscription", "disconnected") and record.get("error") != "none":
                raise ValueError(f"Mac reported an error during {event} in round {number}")
            if event == "echo_round_verified":
                if display_clock is not None and (
                    "echo_window_elapsed_us" in record or "echo_window_mac_uptime_ns" in record
                ):
                    echo_windows[number] = record.get(f"echo_window_{display_clock}")
                last = number * writes_per_round
                counts = (record.get("first_sequence"), record.get("last_sequence"),
                          record.get("verified_writes"))
                if (any(type(value) is not int for value in counts)
                        or counts != (last - writes_per_round + 1, last, writes_per_round)):
                    raise ValueError(f"Mac echo sequence or write count does not match round {number}")
                exchange = record.get("max_exchange_us")
                if type(exchange) is not int or exchange < 0:
                    raise ValueError(f"Mac exchange time in round {number} is invalid")
                longest_exchange = max(longest_exchange, exchange)
                if max_write_gap_us is not None:
                    gap = record.get("max_write_gap_ns")
                    if type(gap) is not int or gap <= 0:
                        raise ValueError(f"Mac write gap in round {number} is missing or invalid")
                    uptime_window = record.get("echo_window_mac_uptime_ns")
                    check_intervals([uptime_window], f"Mac uptime echo window in round {number}", 1)
                    start, end = uptime_window
                    if gap > end - start:
                        raise ValueError(f"Mac write gap in round {number} exceeds its echo window")
                    if gap > max_write_gap_us * 1000:
                        raise ValueError(
                            f"Mac write gap in round {number} exceeds the preset limit: "
                            f"{gap} ns > {max_write_gap_us * 1000} ns"
                        )
                    longest_write_gap_ns = max(longest_write_gap_ns, gap)
            if event == "complete":
                totals = (record.get("completed_rounds"), record.get("expected_rounds"),
                          record.get("verified_writes"), record.get("expected_writes"))
                if (record.get("reason") != "verified" or number != rounds
                        or any(type(value) is not int for value in totals)
                        or totals != (rounds, rounds, verified_writes, verified_writes)):
                    raise ValueError("Mac complete record does not match the requested run")
                complete = True
    if not complete:
        raise ValueError("Mac log has no successful complete record")
    expected = [(number, event) for number in range(1, rounds + 1) for event in ROUND_EVENTS]
    if actual != expected:
        raise ValueError("Mac connection, subscription, disconnect or verified round events do not match")
    cadence = None if max_write_gap_us is None else {
        "max_write_gap_us": (longest_write_gap_ns + 999) // 1000,
        "limit_us": max_write_gap_us,
    }
    if display_clock is None:
        return run_id, longest_exchange, [], None, cadence
    connections = [
        [load_edges[number, "subscription"], load_edges[number, "disconnect_requested"]]
        for number in range(1, rounds + 1)
    ]
    check_intervals(connections, "Mac BLE connection rounds", rounds)
    if legacy_display and not echo_windows:
        return run_id, longest_exchange, connections, "connection", cadence
    if len(echo_windows) != rounds:
        raise ValueError("missing Mac echo load timestamps for one or more rounds")
    load_windows = [echo_windows[number] for number in range(1, rounds + 1)]
    check_intervals(load_windows, "Mac echo load rounds", rounds)
    for number, ((start, end), (subscribed, disconnect)) in enumerate(
        zip(load_windows, connections), 1
    ):
        if not subscribed <= start < end <= disconnect:
            raise ValueError(f"Mac echo load in round {number} outside subscription and disconnect")
    return run_id, longest_exchange, load_windows, "echo_exchange", cadence


def read_words(path, count):
    byte_count = 4 * count
    with path.open("rb") as capture:
        raw = capture.read(byte_count + 1)
    if len(raw) != byte_count:
        raise ValueError(f"{path.name}: expected exactly {byte_count} bytes")
    return struct.unpack(f"<{count}I", raw)


def check_intervals(samples, label, minimum):
    if not isinstance(samples, list) or len(samples) < minimum:
        raise ValueError(f"{label}: expected at least {minimum} timestamp pairs")
    previous_end = 0
    for number, interval in enumerate(samples, 1):
        if (not isinstance(interval, list) or len(interval) != 2
                or any(type(value) is not int for value in interval)
                or interval[0] < previous_end or interval[1] <= interval[0]):
            raise ValueError(f"{label}: invalid or out-of-order timestamp pair {number}")
        previous_end = interval[1]


class InstrumentClock:
    """Bound the Mac time of sampled instrument edges between two shared pulses."""

    _PPM = 1_000_000

    def __init__(self, sync):
        if not isinstance(sync, dict) or sync.keys() != {
            "anchors", "max_rate_error_ppm", "edge_uncertainty_ns",
        }:
            raise ValueError("instrument clock sync requires anchors, max_rate_error_ppm and edge_uncertainty_ns")
        anchors, ppm, uncertainty = sync["anchors"], sync["max_rate_error_ppm"], sync["edge_uncertainty_ns"]
        if (not isinstance(anchors, list) or len(anchors) != 2
                or any(not isinstance(point, list) or len(point) != 3
                       or any(type(value) is not int or value < 0 for value in point)
                       or point[1] > point[2] for point in anchors)):
            raise ValueError("instrument clock sync needs two [instrument ns, Mac lower ns, Mac upper ns] anchors")
        first, last = anchors
        if first[0] >= last[0]:
            raise ValueError("instrument clock sync anchors must be in increasing instrument time")
        if type(ppm) is not int or not 0 <= ppm < self._PPM or type(uncertainty) is not int or uncertainty < 0:
            raise ValueError("instrument clock sync needs valid nonnegative integer rate and edge bounds")
        self.min_rate, self.max_rate = self._PPM - ppm, self._PPM + ppm
        self.uncertainty = uncertainty
        self.max_anchor_bracket = max(point[2] - point[1] for point in anchors)
        # The sampled instrument tick can differ from the physical sync edge.
        # Expand the Mac bracket to cover the time of the nominal tick too.
        sync_error = self._ceil_max(uncertainty)
        self.first, self.last = (
            (time, max(0, low - sync_error), high + sync_error) for time, low, high in anchors
        )

        first, last = self.first, self.last
        span = last[0] - first[0]
        if ((last[2] - first[1]) * self._PPM < span * self.min_rate
                or (last[1] - first[2]) * self._PPM > span * self.max_rate):
            raise ValueError("instrument clock sync anchors contradict the declared clock-rate bound")

    def _ceil_max(self, duration):
        return (duration * self.max_rate + self._PPM - 1) // self._PPM

    def _bounds(self, edge):
        first_time, first_low, first_high = self.first
        last_time, last_low, last_high = self.last
        if not first_time <= edge <= last_time:
            raise ValueError("display timestamp outside the instrument sync anchor span")
        from_first, to_last = edge - first_time, last_time - edge
        # Intersect the possible times propagated forward and backward. Round
        # outward to integer nanoseconds and allow the rate to vary in bounds.
        lower = max(first_low + from_first * self.min_rate // self._PPM,
                    last_low - self._ceil_max(to_last))
        upper = min(first_high + self._ceil_max(from_first),
                    last_high - to_last * self.min_rate // self._PPM)
        return lower, upper

    def mac_window(self, start, end):
        return self._bounds(start - self.uncertainty)[0], self._bounds(end + self.uncertainty)[1]

    def duration_upper_ns(self, start, end):
        lower, upper = self.mac_window(start, end)
        # A common offset error need not inflate durations measured by the
        # same instrument. Use the tighter of the endpoint and rate bounds.
        return min(upper - lower, self._ceil_max(end - start + 2 * self.uncertainty))

    def report(self):
        return {
            "max_rate_error_ppm": self.max_rate - self._PPM,
            "edge_uncertainty_ns": self.uncertainty,
            "max_anchor_bracket_ns": self.max_anchor_bracket,
        }


def check_display(limits_path, capture, run_id, mac_load_windows, clock, alignment):
    limits = json.loads(limits_path.read_text(encoding="utf-8"))
    if not isinstance(limits, dict) or limits.keys() != set(DISPLAY_OPERATIONS):
        raise ValueError("display limits must name full_refresh, partial_refresh, touch_to_visible and wake_to_first_frame")
    if capture.get("run_id") != run_id:
        raise ValueError("display capture run ID differs from the Mac run ID")
    measurements = capture.get("measurements")
    if not isinstance(measurements, dict):
        raise ValueError("display capture has no measurements")
    windows = capture.get("ble_load_windows")
    check_intervals(windows, "BLE load windows", 1)
    for number, (start, end) in enumerate(windows, 1):
        if alignment is not None:
            start, end = alignment.mac_window(start, end)
        if not any(first <= start and end <= last for first, last in mac_load_windows):
            raise ValueError(f"BLE load window {number} outside a Mac BLE load round")

    ticks_per_us = 1 if clock == "elapsed_us" else 1_000
    summary = {}
    for operation in DISPLAY_OPERATIONS:
        budget = limits[operation]
        if not isinstance(budget, dict) or budget.keys() != {"max_us", "min_samples"}:
            raise ValueError(f"display {operation}: expected max_us and min_samples")
        limit, required = budget["max_us"], budget["min_samples"]
        if any(type(value) is not int or value <= 0 for value in (limit, required)):
            raise ValueError(f"display {operation}: max_us and min_samples must be positive integers")
        samples = measurements.get(operation)
        check_intervals(samples, f"display {operation}", required)
        for number, (start, end) in enumerate(samples, 1):
            if not any(first <= start and end <= last for first, last in windows):
                raise ValueError(f"display {operation}: timestamp pair {number} outside a BLE load window")
        # Keep containment in the original units. Round the duration upward
        # so even a single nanosecond above an integral microsecond fails.
        if alignment is not None:
            largest = max(alignment.duration_upper_ns(start, end) for start, end in samples)
        else:
            largest = max(end - start for start, end in samples)
        maximum = (largest + ticks_per_us - 1) // ticks_per_us
        if maximum > limit:
            raise ValueError(f"display {operation}: maximum {maximum} us exceeds {limit} us")
        summary[operation] = {"samples": len(samples), "max_us": maximum, "limit_us": limit}
    return summary


def check_board(args, run_id):
    before = read_words(args.before, len(OBSERVATIONS))
    after = read_words(args.after, len(OBSERVATIONS))
    deltas = [end - start for start, end in zip(before, after)]
    for name, delta in zip(OBSERVATIONS, deltas):
        if delta < 0:
            raise ValueError(f"board {name} counter decreased; capture the run again")
    writes = args.rounds * args.writes_per_round
    for name, delta, expected in zip(OBSERVATIONS[1:], deltas[1:], (args.rounds, writes, writes, args.rounds)):
        if delta != expected:
            raise ValueError(f"board {name}: expected {expected}, observed {delta}")

    if args.echo_receipt is not None:
        low, high, sequence = read_words(args.echo_receipt, 3)
        if (high << 32) | low != int(run_id, 16):
            raise ValueError("board echo receipt run ID differs from the Mac run ID")
        if sequence != writes:
            raise ValueError(f"board echo receipt sequence: expected {writes}, observed {sequence}")

    (exit_status,) = read_words(args.status, 1)
    if exit_status != 6:
        raise ValueError(f"board exit status {exit_status}; expected 6")
    status, applied_limit, polls, max_gap = read_words(args.timing, 4)
    if status != 4 or applied_limit != args.limit_us or polls == 0 or not 0 < max_gap <= applied_limit:
        raise ValueError(
            f"board timing did not pass: status={status}, applied_limit_us={applied_limit}, "
            f"expected_limit_us={args.limit_us}, polls={polls}, max_gap_us={max_gap}"
        )
    return {
        "echo_receipt_verified": args.echo_receipt is not None,
        "writes": writes, "notify_acks": deltas[3], "disconnections": deltas[4],
        "max_gap_us": max_gap, "limit_us": applied_limit, "service_polls": polls,
    }


def check(args):
    capture = None
    clock = None
    alignment = None
    if args.display_capture is not None:
        capture = json.loads(args.display_capture.read_text(encoding="utf-8"))
        if not isinstance(capture, dict):
            raise ValueError("display capture must be a JSON object")
        clock = capture.get("clock", "elapsed_us")
        if clock == "instrument_ns":
            alignment = InstrumentClock(capture.get("clock_sync"))
        elif clock not in ("elapsed_us", "mac_uptime_ns"):
            raise ValueError("display capture clock must be elapsed_us, mac_uptime_ns or instrument_ns")
        elif "clock_sync" in capture:
            raise ValueError("instrument clock sync requires clock=instrument_ns")
    run_id, longest_exchange, mac_load_windows, display_basis, cadence = read_mac_log(
        args.mac_log, args.profile, args.rounds, args.writes_per_round,
        display_clock="mac_uptime_ns" if alignment is not None else clock,
        legacy_display=args.legacy_display_connection_window,
        max_write_gap_us=args.max_write_gap_us,
    )
    report = {
        "profile": args.profile, "run_id": run_id, "rounds": args.rounds,
        "max_mac_exchange_us": longest_exchange, **check_board(args, run_id),
    }
    if cadence is not None:
        report["write_cadence"] = cadence
    if capture is not None:
        report["display_clock"] = clock
        report["display_load_basis"] = display_basis
        if alignment is not None:
            report["display_clock_sync"] = alignment.report()
        report["display_timing"] = check_display(
            args.display_limits, capture, run_id, mac_load_windows, clock, alignment,
        )
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mac_log", type=Path)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("timing", type=Path)
    parser.add_argument("--status", type=Path, required=True, help="4-byte GATT exit status capture")
    parser.add_argument("--echo-receipt", type=Path, help="12-byte board echo acknowledgement receipt")
    parser.add_argument("--profile", choices=("FR29DP-P", "FR29DP-O"), required=True)
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--writes-per-round", type=int, default=12)
    parser.add_argument("--limit-us", type=int, required=True)
    parser.add_argument("--max-write-gap-us", type=int,
                        help="preset maximum interval between successive Mac writes in a round")
    parser.add_argument("--display-limits", type=Path, help="JSON panel timing limits set before capture")
    parser.add_argument("--display-capture", type=Path, help="JSON panel timestamps tagged with the Mac run ID")
    parser.add_argument(
        "--legacy-display-connection-window", action="store_true",
        help="replay old display captures without proving their windows coincide with echo traffic",
    )
    args = parser.parse_args()
    if not 1 <= args.rounds <= 100 or not 1 <= args.writes_per_round <= 1000:
        parser.error("expected 1-100 rounds and 1-1000 writes per round")
    if not 1 <= args.limit_us <= 0xFFFFFFFF:
        parser.error("expected a nonzero uint32 timing limit")
    if (args.display_limits is None) != (args.display_capture is None):
        parser.error("--display-limits and --display-capture must be provided together")
    if args.legacy_display_connection_window and args.display_capture is None:
        parser.error("--legacy-display-connection-window requires --display-capture")
    if args.display_capture is not None and args.echo_receipt is None:
        parser.error("display timing checks require --echo-receipt")
    try:
        print(json.dumps(check(args), sort_keys=True))
    except (OSError, ValueError) as error:
        print(f"FR8029DP BLE check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
