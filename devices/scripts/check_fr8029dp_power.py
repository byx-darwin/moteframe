"""Summarize sampled board current during three verified FR8029DP display workloads."""

import argparse
import csv
from fractions import Fraction
from hashlib import sha256
import io
import json
import math
from pathlib import Path
import re
import sys

from check_fr8029dp_ble import InstrumentClock, check_board, check_intervals, read_mac_log


STATES = ("lit_refresh", "lit_idle", "sleep_connected")


class CurrentTotals:
    """Integrate complete sample spans as integers and clip boundary spans exactly."""

    def __init__(self):
        self.duration = 0
        self.whole_area_twice = 0
        self.partial_area_twice = Fraction(0)
        self.peak = None
        self.largest_gap = 0

    def add(self, left, right, previous, sample):
        first, first_ua = previous
        last, last_ua = sample
        span = right - left
        self.largest_gap = max(self.largest_gap, last - first)
        if (left, right) == (first, last):
            start_ua, end_ua = first_ua, last_ua
            self.whole_area_twice += (start_ua + end_ua) * span
        else:
            slope = Fraction(last_ua - first_ua, last - first)
            start_ua = first_ua + (left - first) * slope
            end_ua = last_ua - (last - right) * slope
            self.partial_area_twice += (start_ua + end_ua) * span
        self.duration += span
        peak = max(start_ua, end_ua)
        self.peak = peak if self.peak is None else max(self.peak, peak)

    def report(self, windows):
        return {
            "windows": windows,
            "duration_ns": self.duration,
            "max_gap_ns": self.largest_gap,
            "average_ua": round((self.whole_area_twice + self.partial_area_twice) / (2 * self.duration)),
            "peak_ua": math.ceil(self.peak),
        }


class _TraceFile(io.FileIO):
    """Hash the same raw bytes that the buffered CSV reader consumes."""

    def __init__(self, path):
        super().__init__(path, "r")
        self.digest = sha256()

    def readinto(self, buffer):
        count = super().readinto(buffer)
        if count:
            self.digest.update(memoryview(buffer)[:count])
        return count


def integrate(path, windows, gap_limit):
    totals = {state: CurrentTotals() for state in STATES}
    previous = None
    cursor = 0
    with _TraceFile(path) as source, io.TextIOWrapper(
        io.BufferedReader(source), encoding="utf-8", newline="",
    ) as trace:
        reader = csv.reader(trace, strict=True)
        if next(reader, None) != ["timestamp_ns", "current_ua"]:
            raise ValueError("current CSV must start with timestamp_ns,current_ua")
        for row in reader:
            try:
                time, current = map(int, row)
            except ValueError:
                raise ValueError(f"current CSV line {reader.line_num}: expected integer ns and uA") from None
            if time < 0 or (previous is not None and time <= previous[0]):
                raise ValueError(f"current CSV line {reader.line_num}: timestamps must strictly increase")
            sample = (time, current)
            if previous is None:
                if time > windows[0][0]:
                    raise ValueError("current trace does not cover the first window start")
            else:
                while cursor < len(windows) and windows[cursor][0] < time:
                    start, end, state = windows[cursor]
                    left, right = max(start, previous[0]), min(end, time)
                    if left < right:
                        if time - previous[0] > gap_limit:
                            raise ValueError(f"{state}: current sample gap exceeds {gap_limit} ns")
                        totals[state].add(left, right, previous, sample)
                    if end > time:
                        break
                    cursor += 1
            previous = sample
    if cursor != len(windows):
        raise ValueError("current trace does not cover all window endpoints")
    return totals, source.digest.hexdigest()


def check(args):
    capture = json.loads(args.capture.read_text(encoding="utf-8"))
    if not isinstance(capture, dict):
        raise ValueError("power capture must be an object")
    expected_digest = capture.get("current_csv_sha256")
    if "current_csv_sha256" in capture and (
        not isinstance(expected_digest, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", expected_digest)
    ):
        raise ValueError("current_csv_sha256 must contain 64 hexadecimal digits")
    clock = capture.get("clock")
    if clock == "instrument_ns":
        alignment = InstrumentClock(capture.get("clock_sync"))
    elif clock == "mac_uptime_ns" and "clock_sync" not in capture:
        alignment = None
    else:
        raise ValueError("power capture needs mac_uptime_ns or instrument_ns with clock sync")
    supply = capture.get("supply_mv")
    gap_limit = capture.get("max_sample_gap_ns")
    if any(type(value) is not int or value <= 0 for value in (supply, gap_limit)):
        raise ValueError("power capture needs positive supply_mv and max_sample_gap_ns")

    run_id, _, mac_windows, basis, cadence = read_mac_log(
        args.mac_log, args.profile, args.rounds, args.writes_per_round,
        display_clock="mac_uptime_ns", legacy_display=False,
        max_write_gap_us=args.max_write_gap_us,
    )
    if capture.get("run_id") != run_id:
        raise ValueError("power capture run ID differs from the Mac run ID")
    board_ble = check_board(args, run_id) if args.board_capture_dir is not None else None
    state_windows = capture.get("windows")
    if not isinstance(state_windows, dict) or state_windows.keys() != set(STATES):
        raise ValueError("power capture must include lit_refresh, lit_idle and sleep_connected windows")
    windows = []
    for state in STATES:
        check_intervals(state_windows[state], state, 1)
        windows.extend((start, end, state) for start, end in state_windows[state])
    windows.sort()
    check_intervals([[start, end] for start, end, _ in windows], "power windows across states", 3)
    for start, end, state in windows:
        if alignment is not None:
            start, end = alignment.mac_window(start, end)
        if not any(first <= start and end <= last for first, last in mac_windows):
            raise ValueError(f"{state}: power window outside a Mac BLE load round")

    totals, trace_digest = integrate(args.current_csv, windows, gap_limit)
    if expected_digest is not None and trace_digest != expected_digest.lower():
        raise ValueError("current CSV SHA-256 differs from the power capture")
    report = {
        "run_id": run_id, "profile": args.profile, "clock": clock,
        "display_load_basis": basis, "supply_mv": supply, "max_sample_gap_ns": gap_limit,
        "board_ble_verified": board_ble is not None,
        "current_trace_sha256": trace_digest,
        "current_trace_verified": expected_digest is not None,
        "states": {state: totals[state].report(len(state_windows[state])) for state in STATES},
    }
    if board_ble is not None:
        report["board_ble"] = board_ble
    if cadence is not None:
        report["write_cadence"] = cadence
    if alignment is not None:
        report["clock_sync"] = alignment.report()
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mac_log", type=Path)
    parser.add_argument("capture", type=Path, help="JSON clock, state windows and measurement settings")
    parser.add_argument("current_csv", type=Path, help="CSV timestamp_ns,current_ua on the capture clock")
    parser.add_argument("--profile", choices=("FR29DP-P", "FR29DP-O"), required=True)
    parser.add_argument("--rounds", type=int, default=10)
    parser.add_argument("--writes-per-round", type=int, default=12)
    parser.add_argument("--board-capture-dir", type=Path, help="directory of raw SWD captures for this run")
    parser.add_argument("--limit-us", type=int, help="configured board BLE service interval limit")
    parser.add_argument("--max-write-gap-us", type=int,
                        help="preset maximum interval between successive Mac writes in a round")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 100 or not 1 <= args.writes_per_round <= 1000:
        parser.error("expected 1-100 rounds and 1-1000 writes per round")
    if (args.board_capture_dir is None) != (args.limit_us is None):
        parser.error("--board-capture-dir and --limit-us must be provided together")
    if args.board_capture_dir is not None:
        if not 1 <= args.limit_us <= 0xFFFFFFFF:
            parser.error("expected a nonzero uint32 timing limit")
        directory = args.board_capture_dir
        args.before = directory / "before.bin"
        args.after = directory / "after.bin"
        args.timing = directory / "timing.bin"
        args.status = directory / "status.bin"
        args.echo_receipt = directory / "echo-receipt.bin"
    try:
        print(json.dumps(check(args), sort_keys=True))
    except (csv.Error, OSError, ValueError) as error:
        print(f"FR8029DP power check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
