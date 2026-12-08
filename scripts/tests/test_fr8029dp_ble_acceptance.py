"""Regressions for comparing the Mac BLE log and FR8029DP SWD captures."""

from hashlib import sha256
import importlib.util
from itertools import product
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


TOOL = Path(__file__).resolve().parents[2] / "devices" / "scripts" / "check_fr8029dp_ble.py"
POWER_TOOL = TOOL.with_name("check_fr8029dp_power.py")
STACK_TOOL = (TOOL.parents[1] / "firmware" / "fr8029dp-bringup"
              / "tools" / "stack_watermark.py")


class Fr8029dpBleAcceptanceTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name)
        self.before = (8, 2, 6, 6, 2)
        self.after = (10, 4, 12, 12, 4)
        self.timing = (4, 180, 800, 180)
        self.status = (6,)
        self.echo_receipt = (0x89ABCDEF, 0x01234567, 6)
        self.display_limits = {
            name: {"max_us": 10_000, "min_samples": 2}
            for name in ("full_refresh", "partial_refresh", "touch_to_visible", "wake_to_first_frame")
        }
        self.display_capture = {
            "run_id": "0123456789abcdef",
            "ble_load_windows": [[200_000, 300_000], [710_000, 790_000]],
            "measurements": {
                name: [[200_000, 205_000], [780_000, 790_000]] for name in self.display_limits
            },
        }
        self.events = [
            {"event": "authorization", "value": 3},
            {"event": "bluetooth_state", "value": 5},
        ]
        for round_number in (1, 2):
            self.record("connected", round_number)
            self.record("subscription", round_number, enabled=True, error="none")
            self.record("disconnect_requested", round_number)
            self.record("disconnected", round_number, error="none")
            self.record(
                "echo_round_verified", round_number, first_sequence=round_number * 3 - 2,
                last_sequence=round_number * 3, verified_writes=3, max_exchange_us=100000,
                echo_window_elapsed_us=[200_000, 300_000] if round_number == 1 else [700_000, 800_000],
            )
        self.record(
            "complete", 2, reason="verified", completed_rounds=2, expected_rounds=2,
            verified_writes=6, expected_writes=6, interval_ms=100,
        )

    def record(self, event, round_number, **fields):
        self.events.append(dict(
            event=event, round=round_number, name="FR29DP-O", run_id="0123456789abcdef",
            elapsed_us=(len(self.events) - 1) * 100000, **fields,
        ))

    def run_check(self, *, include_receipt=False, include_display=False, legacy_display=False,
                  extra_options=()):
        log = self.path / "mac.jsonl"
        log.write_text("".join(json.dumps(event) + "\n" for event in self.events))
        options = []
        if include_display:
            limits = self.path / "display-limits.json"
            capture = self.path / "display-capture.json"
            limits.write_text(json.dumps(self.display_limits))
            capture.write_text(json.dumps(self.display_capture))
            options = ["--display-limits", str(limits), "--display-capture", str(capture)]
        self.write_board_captures()
        return subprocess.run(
            [
                sys.executable, str(TOOL), str(log), str(self.path / "before.bin"),
                str(self.path / "after.bin"), str(self.path / "timing.bin"),
                "--status", str(self.path / "status.bin"), "--profile", "FR29DP-O",
                "--rounds", "2", "--writes-per-round", "3",
                "--limit-us", "180",
                *(["--echo-receipt", str(self.path / "echo-receipt.bin")] if include_receipt else []),
                *options,
                *(["--legacy-display-connection-window"] if legacy_display else []),
                *extra_options,
            ], text=True, capture_output=True, check=False,
        )

    def assert_rejected(self, message):
        result = self.run_check()
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)
        self.assertEqual(result.stdout, "")

    def test_accepts_matching_board_captures_and_inclusive_timing_limit(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual((report["rounds"], report["notify_acks"], report["max_gap_us"]), (2, 6, 180))
        self.assertFalse(report["echo_receipt_verified"])
        self.assertNotIn("display_timing", report)

    def test_accepts_complete_display_capture_at_the_limit(self):
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["display_load_basis"], "echo_exchange")
        self.assertEqual(set(report["display_timing"]), self.display_limits.keys())
        self.assertEqual(
            report["display_timing"]["full_refresh"],
            {"samples": 2, "max_us": 10_000, "limit_us": 10_000},
        )

    def use_mac_uptime(self):
        # Above 2**53 to detect timestamp rounding through a floating-point clock.
        origin = 9_007_199_254_741_115
        self.display_capture["clock"] = "mac_uptime_ns"
        for event in self.events:
            if "elapsed_us" in event:
                event["mac_uptime_ns"] = origin + event["elapsed_us"] * 1000
            if "echo_window_elapsed_us" in event:
                event["echo_window_mac_uptime_ns"] = [
                    origin + endpoint * 1000 for endpoint in event["echo_window_elapsed_us"]
                ]
        series = [self.display_capture["ble_load_windows"]]
        series.extend(self.display_capture["measurements"].values())
        for intervals in series:
            for interval in intervals:
                interval[:] = [origin + endpoint * 1000 for endpoint in interval]

    def test_accepts_native_mac_uptime_and_reports_microseconds(self):
        self.use_mac_uptime()
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["display_clock"], "mac_uptime_ns")
        self.assertEqual(report["display_timing"]["full_refresh"]["max_us"], 10_000)

    def test_display_accepts_write_cadence_at_the_limit(self):
        self.use_mac_uptime()
        for event in self.events:
            if event["event"] == "echo_round_verified":
                event["max_write_gap_ns"] = 50_000_000
        result = self.run_check(
            include_receipt=True, include_display=True, extra_options=("--max-write-gap-us", "50000"),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["write_cadence"], {
            "max_write_gap_us": 50_000, "limit_us": 50_000,
        })

    def test_rejects_write_gap_one_nanosecond_over_limit_in_a_later_round(self):
        self.use_mac_uptime()
        rounds = [event for event in self.events if event["event"] == "echo_round_verified"]
        rounds[0]["max_write_gap_ns"] = 50_000_000
        rounds[1]["max_write_gap_ns"] = 50_000_001
        result = self.run_check(
            include_receipt=True, include_display=True, extra_options=("--max-write-gap-us", "50000"),
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("write gap in round 2 exceeds", result.stderr)

    def test_write_cadence_requires_evidence_in_every_round(self):
        self.use_mac_uptime()
        rounds = [event for event in self.events if event["event"] == "echo_round_verified"]
        rounds[0]["max_write_gap_ns"] = 50_000_000
        result = self.run_check(extra_options=("--max-write-gap-us", "50000"))
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("write gap in round 2 is missing or invalid", result.stderr)
        legacy = self.run_check()
        self.assertEqual(legacy.returncode, 0, legacy.stderr)
        self.assertNotIn("write_cadence", json.loads(legacy.stdout))

    def test_rejects_write_gap_longer_than_echo_window(self):
        self.use_mac_uptime()
        first = next(event for event in self.events if event["event"] == "echo_round_verified")
        start, end = first["echo_window_mac_uptime_ns"]
        first["max_write_gap_ns"] = end - start + 1
        result = self.run_check(extra_options=("--max-write-gap-us", "200000"))
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("write gap in round 1 exceeds its echo window", result.stderr)

    def test_rejects_windows_during_idle_time_inside_connection(self):
        self.use_mac_uptime()
        first = next(event for event in self.events if event["event"] == "echo_round_verified")
        start, end = first["echo_window_mac_uptime_ns"]
        for exchange in ([start + 1, end], [start, end - 1]):
            with self.subTest(exchange=exchange):
                first["echo_window_mac_uptime_ns"] = exchange
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn("outside a Mac BLE load round", result.stderr)

    def test_rejects_echo_exchange_outside_subscription_bounds(self):
        first = next(event for event in self.events if event["event"] == "echo_round_verified")
        for exchange in ([199_999, 300_000], [200_000, 300_001], [200_001, 200_000], [True, 300_000]):
            with self.subTest(exchange=exchange):
                first["echo_window_elapsed_us"] = exchange
                result = self.run_check(include_receipt=True, include_display=True, legacy_display=True)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn("Mac echo load", result.stderr)

    def test_legacy_connection_window_requires_explicit_replay_option(self):
        for event in self.events:
            event.pop("echo_window_elapsed_us", None)
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("missing Mac echo load", result.stderr)
        result = self.run_check(include_receipt=True, include_display=True, legacy_display=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["display_load_basis"], "connection")
        self.assertEqual(self.run_check(include_receipt=True).returncode, 0)

    def test_rejects_mixed_legacy_and_echo_windows(self):
        first = next(event for event in self.events if event["event"] == "echo_round_verified")
        del first["echo_window_elapsed_us"]
        result = self.run_check(include_receipt=True, include_display=True, legacy_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("missing Mac echo load", result.stderr)

    def use_instrument_clock(self, *, fast_ppm=0, bound_ppm=0, edge_ns=0):
        origin = 9_007_199_254_741_115
        scale = 1_000_000 + fast_ppm

        def mac(time_ns):
            return origin + time_ns * scale // 1_000_000

        for event in self.events:
            if "elapsed_us" in event:
                event["mac_uptime_ns"] = mac(event["elapsed_us"] * 1_000)
            if "echo_window_elapsed_us" in event:
                event["echo_window_mac_uptime_ns"] = [
                    mac(time_us * 1_000) for time_us in event["echo_window_elapsed_us"]
                ]
        self.display_capture["clock"] = "instrument_ns"
        self.display_capture["clock_sync"] = {
            "anchors": [[0, origin, origin], [1_000_000_000, mac(1_000_000_000), mac(1_000_000_000)]],
            "max_rate_error_ppm": bound_ppm,
            "edge_uncertainty_ns": edge_ns,
        }
        for intervals in [self.display_capture["ble_load_windows"], *self.display_capture["measurements"].values()]:
            for interval in intervals:
                interval[:] = [time_us * 1_000 for time_us in interval]

    def test_accepts_instrument_annotations_with_offset_and_rate_difference(self):
        self.use_instrument_clock(fast_ppm=100, bound_ppm=100)
        for limits in self.display_limits.values():
            limits["max_us"] = 10_001
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["display_clock"], "instrument_ns")
        self.assertEqual(report["display_load_basis"], "echo_exchange")
        self.assertEqual(report["display_timing"]["full_refresh"]["max_us"], 10_001)
        self.assertEqual(report["display_clock_sync"]["max_rate_error_ppm"], 100)

    def test_instrument_load_boundary_includes_edge_uncertainty(self):
        self.use_instrument_clock(edge_ns=1)
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("outside a Mac BLE load round", result.stderr)

    def test_instrument_load_boundary_includes_sync_bracket(self):
        self.use_instrument_clock()
        for anchor in self.display_capture["clock_sync"]["anchors"]:
            anchor[1] -= 1
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("outside a Mac BLE load round", result.stderr)

    def test_instrument_display_budget_includes_uncertainty(self):
        self.use_instrument_clock(edge_ns=1)
        self.display_capture["ble_load_windows"][0][0] += 2
        self.display_capture["ble_load_windows"][0][1] -= 2
        for samples in self.display_capture["measurements"].values():
            samples[0][0] += 2
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("full_refresh: maximum 10001 us exceeds 10000 us", result.stderr)

    def test_clock_rate_check_allows_sampling_error_at_sync_pulses(self):
        self.use_instrument_clock(edge_ns=1)
        first, last = self.display_capture["clock_sync"]["anchors"]
        first[1:] = [first[1] + 1, first[2] + 1]
        last[1:] = [last[1] - 1, last[2] - 1]
        for window in self.display_capture["ble_load_windows"]:
            window[0] += 2
            window[1] -= 2
        for name, samples in self.display_capture["measurements"].items():
            samples[0][0] += 2
            samples[1][1] -= 2
            self.display_limits[name]["max_us"] += 1
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["display_clock_sync"]["max_anchor_bracket_ns"], 0)

    def test_rejects_instrument_rate_outside_declared_bound(self):
        self.use_instrument_clock(fast_ppm=100, bound_ppm=99)
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("anchors contradict", result.stderr)

    def test_rejects_instrument_extrapolation_and_invalid_sync(self):
        self.use_instrument_clock()
        sync = self.display_capture["clock_sync"]
        origin = sync["anchors"][0][1]
        point = origin + 200_000_001
        sync["anchors"][0] = [200_000_001, point, point]
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("outside the instrument sync anchor span", result.stderr)
        for invalid in (
            {**sync, "anchors": []},
            {**sync, "anchors": list(reversed(sync["anchors"]))},
            {**sync, "edge_uncertainty_ns": True},
            {**sync, "max_rate_error_ppm": -1},
        ):
            with self.subTest(invalid=invalid):
                self.display_capture["clock_sync"] = invalid
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn("instrument clock sync", result.stderr)
        del self.display_capture["clock_sync"]
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("instrument clock sync", result.stderr)

    def test_clock_bounds_cover_variable_rate_between_sync_anchors(self):
        spec = importlib.util.spec_from_file_location("display_clock_oracle", TOOL)
        tool = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tool)
        alignment = tool.InstrumentClock({
            "anchors": [[0, 100, 102], [10, 108, 112]],
            "edge_uncertainty_ns": 0,
            "max_rate_error_ppm": 500_000,
        })
        compatible = 0
        for initial, steps in product(range(100, 103), product((1, 2, 3), repeat=5)):
            elapsed = [initial]
            for step in steps:
                elapsed.append(elapsed[-1] + step)
            if not 108 <= elapsed[-1] <= 112:
                continue
            compatible += 1
            for start in range(5):
                for end in range(start + 1, 6):
                    lower, upper = alignment.mac_window(start * 2, end * 2)
                    self.assertLessEqual(lower, elapsed[start])
                    self.assertGreaterEqual(upper, elapsed[end])
                    self.assertGreaterEqual(
                        alignment.duration_upper_ns(start * 2, end * 2), elapsed[end] - elapsed[start],
                    )
        self.assertGreater(compatible, 0)

    def write_board_captures(self):
        for name, words in (("before", self.before), ("after", self.after),
                            ("timing", self.timing), ("status", self.status),
                            ("echo-receipt", self.echo_receipt)):
            (self.path / f"{name}.bin").write_bytes(struct.pack(f"<{len(words)}I", *words))

    def run_power_check(self, *, capture_update=None, rows=None, trace_bytes=None,
                        board_options=(), extra_options=()):
        self.write_board_captures()
        self.use_mac_uptime()
        origin = 9_007_199_254_741_115
        windows = {
            "lit_refresh": [[origin + 210_000_000, origin + 220_000_000]],
            "lit_idle": [[origin + 230_000_000, origin + 240_000_000]],
            "sleep_connected": [[origin + 250_000_000, origin + 260_000_000]],
        }
        capture = {
            "clock": "mac_uptime_ns", "run_id": "0123456789abcdef",
            "supply_mv": 3300, "max_sample_gap_ns": 10_000_000, "windows": windows,
        }
        if capture_update is not None:
            capture_update(capture)
        path = self.path / "power.json"
        path.write_text(json.dumps(capture))
        trace = self.path / "current.csv"
        if trace_bytes is None:
            if rows is None:
                rows = [
                    (210_000_000, 10_000), (215_000_000, 20_000), (220_000_000, 30_000),
                    (230_000_000, 5_000), (240_000_000, 5_000),
                    (250_000_000, 300), (260_000_000, 700),
                ]
            trace_bytes = ("timestamp_ns,current_ua\n" +
                           "".join(f"{origin + t},{current}\n" for t, current in rows)).encode()
        trace.write_bytes(trace_bytes)
        log = self.path / "mac.jsonl"
        log.write_text("".join(json.dumps(event) + "\n" for event in self.events))
        return subprocess.run([
            sys.executable, str(POWER_TOOL), str(log), str(path), str(trace),
            "--profile", "FR29DP-O", "--rounds", "2", "--writes-per-round", "3",
            *board_options,
            *extra_options,
        ], text=True, capture_output=True, check=False)

    def test_power_report_measures_three_connected_states_in_microamps(self):
        result = self.run_power_check()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        refresh = report["states"]["lit_refresh"]
        self.assertEqual(refresh["duration_ns"], 10_000_000)
        self.assertEqual(refresh["average_ua"], 20_000)
        self.assertEqual(refresh["peak_ua"], 30_000)
        self.assertEqual(report["states"]["lit_idle"]["average_ua"], 5_000)
        self.assertEqual(report["states"]["sleep_connected"]["average_ua"], 500)
        self.assertEqual(report["display_load_basis"], "echo_exchange")
        self.assertIs(report["board_ble_verified"], False)
        self.assertIs(report["current_trace_verified"], False)

    def test_power_check_hashes_original_csv_bytes(self):
        original = self.run_power_check()
        self.assertEqual(original.returncode, 0, original.stderr)
        trace = (self.path / "current.csv").read_bytes()
        for newline in (b"\n", b"\r\n", b"\r"):
            with self.subTest(newline=newline):
                source = trace.replace(b"\n", newline)
                digest = sha256(source).hexdigest()

                def bind(capture):
                    capture["current_csv_sha256"] = digest.upper()

                result = self.run_power_check(capture_update=bind, trace_bytes=source)
                self.assertEqual(result.returncode, 0, result.stderr)
                report = json.loads(result.stdout)
                self.assertEqual(report["states"], json.loads(original.stdout)["states"])
                self.assertEqual(report["current_trace_sha256"], digest)
                self.assertIs(report["current_trace_verified"], True)

    def test_power_check_rejects_a_swapped_trace_with_the_same_time_range(self):
        original = self.run_power_check()
        self.assertEqual(original.returncode, 0, original.stderr)
        trace = (self.path / "current.csv").read_bytes()

        def bind(capture):
            capture["current_csv_sha256"] = sha256(trace).hexdigest()

        swapped = self.run_power_check(capture_update=bind,
                                       trace_bytes=trace.replace(b",20000", b",21000"))
        self.assertEqual(swapped.returncode, 1, swapped.stderr)
        self.assertEqual(swapped.stdout, "")
        self.assertIn("current CSV SHA-256 differs", swapped.stderr)

    def test_power_check_rejects_an_invalid_csv_digest(self):
        for value in (None, "ab" * 31, "xz" * 32):
            with self.subTest(value=value):
                def bind(capture):
                    capture["current_csv_sha256"] = value

                result = self.run_power_check(capture_update=bind)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertIn("current_csv_sha256 must contain 64 hexadecimal digits", result.stderr)

    def test_power_check_can_bind_board_acknowledgements_and_timing_to_its_mac_run(self):
        result = self.run_power_check(board_options=(
            "--board-capture-dir", str(self.path), "--limit-us", "180",
        ))
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertIs(report["board_ble_verified"], True)
        self.assertIs(report["board_ble"]["echo_receipt_verified"], True)
        self.assertEqual(report["board_ble"]["notify_acks"], 6)
        self.assertEqual(report["board_ble"]["max_gap_us"], 180)
        self.assertEqual(report["states"]["sleep_connected"]["average_ua"], 500)

    def test_power_check_applies_the_same_write_cadence_limit(self):
        rounds = [event for event in self.events if event["event"] == "echo_round_verified"]
        for event in rounds:
            event["max_write_gap_ns"] = 49_999_999
        options = ("--max-write-gap-us", "50000")
        result = self.run_power_check(extra_options=options)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["write_cadence"]["max_write_gap_us"], 50_000)
        rounds[-1]["max_write_gap_ns"] = 71_000_000
        result = self.run_power_check(extra_options=options)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("write gap in round 2 exceeds", result.stderr)

    def test_power_check_rejects_inconsistent_raw_board_captures(self):
        for field, value, error in (
            ("echo_receipt", (0x89ABCDEE, 0x01234567, 6), "board echo receipt run ID differs"),
            ("after", (10, 4, 12, 11, 4), "board Notify ACKs: expected 6, observed 5"),
            ("timing", (4, 180, 800, 181), "board timing did not pass"),
            ("status", (5,), "board exit status 5"),
        ):
            with self.subTest(field=field):
                original = getattr(self, field)
                setattr(self, field, value)
                try:
                    result = self.run_power_check(board_options=(
                        "--board-capture-dir", str(self.path), "--limit-us", "180",
                    ))
                    self.assertEqual(result.returncode, 1, result.stderr)
                    self.assertEqual(result.stdout, "")
                    self.assertIn(error, result.stderr)
                finally:
                    setattr(self, field, original)

    def test_power_check_requires_the_board_directory_and_configured_limit_together(self):
        for options in (("--limit-us", "180"), ("--board-capture-dir", str(self.path))):
            with self.subTest(options=options):
                result = self.run_power_check(board_options=options)
                self.assertEqual(result.returncode, 2)
                self.assertIn("must be provided together", result.stderr)

    def test_power_window_outside_verified_ble_load_is_refused(self):
        def outside(capture):
            capture["windows"]["sleep_connected"][0][1] += 50_000_000

        result = self.run_power_check(capture_update=outside)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("outside a Mac BLE load round", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_power_no_window_may_use_a_gap_in_the_current_trace(self):
        def tighter(capture):
            capture["max_sample_gap_ns"] = 6_000_000

        result = self.run_power_check(capture_update=tighter)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("sample gap", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_power_rejects_incomplete_coverage(self):
        result = self.run_power_check(rows=[
            (210_000_000, 20_000), (220_000_000, 20_000), (230_000_000, 5_000),
            (240_000_000, 5_000), (250_000_000, 300), (259_000_000, 300),
        ])
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("does not cover", result.stderr)

    def test_rejects_native_sample_one_nanosecond_over_budget(self):
        self.use_mac_uptime()
        self.display_capture["measurements"]["partial_refresh"][-1][0] -= 1
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("partial_refresh: maximum 10001 us exceeds 10000 us", result.stderr)

    def test_rejects_native_window_one_nanosecond_after_mac_disconnect_request(self):
        self.use_mac_uptime()
        self.display_capture["ble_load_windows"][0][1] += 1
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("outside a Mac BLE load round", result.stderr)

    def test_rejects_native_capture_without_mac_uptime_in_log(self):
        self.use_mac_uptime()
        subscription = next(event for event in self.events if event["event"] == "subscription")
        del subscription["mac_uptime_ns"]
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("Mac mac_uptime_ns", result.stderr)

    def test_rejects_unsupported_display_clock(self):
        self.display_capture["clock"] = "utc_ns"
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("display capture clock", result.stderr)

    def test_requires_board_echo_receipt_for_display_capture(self):
        result = self.run_check(include_display=True)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("--echo-receipt", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_rejects_display_capture_from_another_ble_run(self):
        self.display_capture["run_id"] = "fedcba9876543210"
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("display capture run ID", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_rejects_display_timing_one_microsecond_over_budget(self):
        self.display_capture["measurements"]["wake_to_first_frame"][-1][-1] += 1
        self.display_capture["ble_load_windows"][-1][-1] += 1
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("wake_to_first_frame", result.stderr)
        self.assertIn("10001", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_rejects_refresh_that_crosses_a_ble_disconnect(self):
        self.display_capture["measurements"]["full_refresh"] = [
            [298_000, 305_000], [780_000, 790_000],
        ]
        result = self.run_check(include_receipt=True, include_display=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("full_refresh", result.stderr)
        self.assertIn("BLE load window", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_rejects_empty_or_overlapping_ble_load_windows(self):
        for windows in ([], [[200_000, 290_001], [290_000, 300_000]]):
            with self.subTest(windows=windows):
                self.display_capture["ble_load_windows"] = windows
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("BLE load windows", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_rejects_declared_windows_outside_the_mac_load_rounds(self):
        for windows in (
            [[199_999, 300_000], [710_000, 790_000]],  # Before subscription.
            [[200_000, 300_001], [710_000, 790_000]],  # After requesting disconnect.
            [[200_000, 790_000]],  # Covers both valid samples but bridges the reconnect.
        ):
            with self.subTest(windows=windows):
                self.display_capture["ble_load_windows"] = windows
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("outside a Mac BLE load round", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_joint_display_requires_valid_monotonic_mac_timestamps(self):
        event = next(event for event in self.events if event["event"] == "subscription")
        for elapsed in (None, True, -1, 99_999):
            with self.subTest(elapsed=elapsed):
                event["elapsed_us"] = elapsed
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("Mac elapsed_us", result.stderr)
                self.assertEqual(result.stdout, "")
        del event["elapsed_us"]
        self.assertEqual(self.run_check(include_receipt=True).returncode, 0)
        self.assertIn("Mac elapsed_us", self.run_check(
            include_receipt=True, include_display=True,
        ).stderr)

    def test_rejects_invalid_display_limits(self):
        for limit in (0, True, 10_000.5):
            with self.subTest(limit=limit):
                self.display_limits["full_refresh"]["max_us"] = limit
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("full_refresh", result.stderr)
                self.assertIn("positive integers", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_rejects_missing_display_metrics_or_samples(self):
        for samples in ([], [[0, 5_000]], None):
            with self.subTest(samples=samples):
                if samples is None:
                    del self.display_capture["measurements"]["touch_to_visible"]
                else:
                    self.display_capture["measurements"]["touch_to_visible"] = samples
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("touch_to_visible", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_rejects_invalid_or_out_of_order_display_timestamps(self):
        for interval in (
            [False, 790_000], [780_000, None], [780_000], [780_000, 780_000], [204_999, 209_999],
        ):
            with self.subTest(interval=interval):
                self.display_capture["measurements"]["partial_refresh"][-1] = interval
                result = self.run_check(include_receipt=True, include_display=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("partial_refresh", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_binds_the_board_acknowledgements_to_the_mac_run(self):
        result = self.run_check(include_receipt=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(json.loads(result.stdout)["echo_receipt_verified"])

        self.echo_receipt = (0x89ABCDEE, 0x01234567, 6)
        result = self.run_check(include_receipt=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("run ID", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_rejects_a_gap_despite_matching_board_counters(self):
        for sequence in (5, 7, 0xFFFFFFFF):
            with self.subTest(sequence=sequence):
                self.echo_receipt = (0x89ABCDEF, 0x01234567, sequence)
                result = self.run_check(include_receipt=True)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("sequence", result.stderr)
                self.assertEqual(result.stdout, "")

    def test_refuses_a_truncated_echo_receipt(self):
        self.echo_receipt = self.echo_receipt[:2]
        result = self.run_check(include_receipt=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("12 bytes", result.stderr)

    def test_refuses_a_sequence_gap_despite_matching_totals(self):
        rounds = [event for event in self.events if event["event"] == "echo_round_verified"]
        rounds[-1]["first_sequence"] = 5
        self.assert_rejected("sequence")

    def test_refuses_mixed_mac_runs(self):
        self.events[6]["run_id"] = "fedcba9876543210"
        self.assert_rejected("run ID")

    def test_refuses_an_unfinished_mac_run(self):
        self.events.pop()
        self.assert_rejected("complete")

    def test_refuses_mac_error_before_a_matching_completion(self):
        self.events[-2]["event"] = "failed"
        self.assert_rejected("Mac logged failed")

    def test_refuses_missing_disconnect_even_when_the_round_summary_remains(self):
        self.events = [event for event in self.events if event["event"] != "disconnected"]
        self.assert_rejected("disconnect or verified round events")

    def test_refuses_an_extra_disconnection(self):
        self.after = (10, 4, 12, 12, 5)
        self.assert_rejected("disconnections")

    def test_refuses_one_missing_notify_ack(self):
        self.after = (10, 4, 12, 11, 4)
        self.assert_rejected("Notify ACKs")

    def test_refuses_a_counter_reset(self):
        self.after = (10, 4, 12, 12, 1)
        self.assert_rejected("decreased")

    def test_refuses_unfinished_reconfigured_or_exceeded_timing(self):
        for timing in ((1, 180, 800, 180), (4, 181, 800, 180), (5, 180, 800, 181),
                       (4, 180, 800, 181), (4, 180, 0, 180)):
            with self.subTest(timing=timing):
                self.timing = timing
                self.assert_rejected("timing")

    def test_refuses_truncated_swd_capture(self):
        self.before = self.before[:-1]
        self.assert_rejected("20 bytes")

    def test_refuses_failed_firmware_exit_even_if_timing_passes(self):
        self.status = (32,)
        self.assert_rejected("exit status 32")

    def test_refuses_malformed_mac_log(self):
        self.events[4] = {"round": 1, "error": "none"}
        self.assert_rejected("has no event")


class Fr8029dpStackAcceptanceTests(unittest.TestCase):
    BARE = """__stack_bottom A 2000c000 0
__stack_top A 2000d000 0
__vectors T 10080000 0
__sdata D 20002000 0
__edata D 20002200 0
__sbss B 20002200 0
__ebss B 2000aabc 0
fr29dp_phase D 20002004 4
"""
    RTOS = """fr29dp_heartbeat_task T 10082100 20
heartbeat_stack b 20002a80 8000
idle_stack b 20002680 400
"""

    def setUp(self):
        spec = importlib.util.spec_from_file_location("stack_watermark", STACK_TOOL)
        self.tool = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.tool)
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.capture = Path(folder.name)

    def write_stack(self, name, size, free):
        (self.capture / f"{name}.bin").write_bytes(b"\xa5" * free + b"\x5a" * (size - free))

    def make_rtos_capture(self, *, ble_free=512, phase=3):
        (self.capture / "phase.bin").write_bytes(struct.pack("<I", phase))
        (self.capture / "vtor.bin").write_bytes(struct.pack("<I", 0x10080000))
        self.write_stack("msp", 4096, 3000)
        self.write_stack("idle", 1024, 800)
        self.write_stack("ble", 32768, ble_free)
        return self.tool.parse_layout(self.BARE + self.RTOS)

    def test_bare_acceptance_uses_only_main_stack(self):
        layout = self.tool.parse_layout(self.BARE)
        self.assertEqual(layout["runtime"], "bare")
        self.assertEqual(layout["captures"]["msp"], (0x2000c000, 4096))
        (self.capture / "phase.bin").write_bytes(struct.pack("<I", 1))
        (self.capture / "vtor.bin").write_bytes(struct.pack("<I", 0x10080000))
        self.write_stack("msp", 4096, 751)
        report = self.tool.inspect_capture(layout, self.capture)
        self.assertEqual(report["free_bytes"], {"msp": 748})

    def test_freertos_ble_stack_at_512_bytes_is_accepted(self):
        layout = self.make_rtos_capture()
        report = self.tool.inspect_capture(layout, self.capture)
        self.assertEqual(layout["captures"]["ble"], (0x20002a80, 32768))
        self.assertEqual(report["free_bytes"], {"msp": 3000, "ble": 512, "idle": 800})

    def test_posix_nm_can_omit_the_zero_size_of_linker_labels(self):
        explicit = self.BARE + self.RTOS
        omitted = "\n".join(line.removesuffix(" 0") for line in explicit.splitlines())
        self.assertEqual(self.tool.parse_layout(omitted), self.tool.parse_layout(explicit))

    def test_posix_nm_must_report_sizes_for_stack_and_phase_objects(self):
        explicit = self.BARE + self.RTOS
        for object_name, line, message in (
            ("fr29dp_phase", "fr29dp_phase D 20002004 4", "phase location"),
            ("heartbeat_stack", "heartbeat_stack b 20002a80 8000", "ble task stack range"),
        ):
            with self.subTest(object_name=object_name), self.assertRaisesRegex(ValueError, message):
                self.tool.parse_layout(explicit.replace(line, line.rsplit(" ", 1)[0]))

    def test_freertos_ble_stack_just_below_threshold_is_rejected(self):
        layout = self.make_rtos_capture(ble_free=511)
        with self.assertRaisesRegex(ValueError, "ble.*512"):
            self.tool.inspect_capture(layout, self.capture)

    def test_product_minimums_apply_to_every_stack_and_allow_equality(self):
        layout = self.make_rtos_capture(ble_free=1024)
        minimums = {"msp": 3000, "ble": 1024, "idle": 800}
        report = self.tool.inspect_capture(layout, self.capture, minimums)
        self.assertEqual(report["minimum_free_bytes"], minimums)
        for stack, minimum in minimums.items():
            with self.subTest(stack=stack):
                with self.assertRaisesRegex(ValueError, rf"{stack} stack.*requires.*{minimum + 4}"):
                    self.tool.inspect_capture(layout, self.capture, minimums | {stack: minimum + 4})

    def test_product_minimums_must_be_possible_for_the_selected_image(self):
        bare = self.tool.parse_layout(self.BARE)
        freertos = self.tool.parse_layout(self.BARE + self.RTOS)
        for layout, minimums, error in (
            (bare, {"idle": 512}, "idle.*not present"),
            (bare, {"ble": 512}, "ble.*not present"),
            (bare, {"msp": 7}, "msp.*multiple of 4"),
            (bare, {"msp": 0}, "msp.*at least 4"),
            (bare, {"msp": 4096}, "msp.*below.*4096"),
            (freertos, {"ble": 508}, "ble.*at least 512"),
        ):
            with self.subTest(minimums=minimums):
                with self.assertRaisesRegex(ValueError, error):
                    self.tool.stack_minimums(layout, minimums)

    def test_rejects_truncated_untouched_and_faulted_capture(self):
        layout = self.make_rtos_capture()
        self.write_stack("ble", 32767, 512)
        with self.assertRaisesRegex(ValueError, "ble.bin.*32768"):
            self.tool.inspect_capture(layout, self.capture)
        layout = self.make_rtos_capture(ble_free=32768)
        with self.assertRaisesRegex(ValueError, "ble.*unchanged"):
            self.tool.inspect_capture(layout, self.capture)
        layout = self.make_rtos_capture(phase=0x104)
        with self.assertRaisesRegex(ValueError, "phase.*0x104"):
            self.tool.inspect_capture(layout, self.capture)

    def test_rejects_stack_capture_from_a_different_active_slot(self):
        layout = self.make_rtos_capture()
        (self.capture / "vtor.bin").write_bytes(struct.pack("<I", 0x10042000))
        with self.assertRaisesRegex(ValueError, "VTOR.*0x10042000"):
            self.tool.inspect_capture(layout, self.capture)

    def test_rejects_incomplete_overlap_or_duplicate_linked_stack_ranges(self):
        for symbols in (
            self.BARE + self.RTOS.splitlines()[0],
            self.BARE + self.RTOS.replace("20002680", "20002a7c"),
            self.BARE + "__stack_top A 2000d800 0\n",
        ):
            with self.subTest(symbols=symbols):
                with self.assertRaises(ValueError):
                    self.tool.parse_layout(symbols)
