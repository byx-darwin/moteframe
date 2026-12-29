"""Offline controls for the reviewed contracts, profiles and power domain."""
import copy
import unittest
from unittest.mock import patch

from scripts import delivery, profile_budget as profiles


class ApprovalTests(unittest.TestCase):
    def test_changed_exception_needs_new_decision_and_evidence(self):
        rev = "a" * 40
        old = dict(revision=rev, lock_sha256="b"*64, bin="demo", rules={
            k: dict(source="downstream.md", mode="inherit", scope="demo", evidence="e1")
            for k in ("DS-01", "DS-02")})
        old["rules"]["RT-03"] = dict(source="runtime-safety.md", scope="demo", mode="exception",
                                    evidence="e1", reason="legacy", protection="guard", approval="a1",
                                    reviewed=rev, expires="2027-01-01", exit="sdk-2")
        delivery.upgrade(old, old)
        for field, value in [("expires", "2037-01-01"), ("protection", "other"),
                             ("reason", "other"), ("exit", "sdk-4"), ("scope", "subset")]:
            for refresh in ({}, {"evidence": "e2"}, {"approval": "a2"}):
                new = copy.deepcopy(old)
                new["rules"]["RT-03"].update({field: value}, **refresh)
                with self.subTest(field=field, refresh=refresh), self.assertRaises(ValueError):
                    delivery.upgrade(old, new)
            new["rules"]["RT-03"].update(approval="a2", evidence="e2")
            delivery.upgrade(old, new)


class MatrixTests(unittest.TestCase):
    def test_signed_budget_requires_an_independent_matching_pair(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            first = Path(tmp) / "bare-a-peripheral.elf"
            second = first.parent / "repeat" / first.name
            second.parent.mkdir()
            for path in (first, second):
                path.write_bytes(b"first ELF")
                path.with_suffix(".bin").write_bytes(b"first payload")
            profiles.check_repeat(first, first.read_bytes())
            for original, repeat in ((first, second), (first.with_suffix(".bin"), second.with_suffix(".bin"))):
                data = original.read_bytes()
                for changed in (data[:-1], data[:-1]+b"!"):
                    repeat.write_bytes(changed)
                    with self.assertRaisesRegex(ValueError, "repeat"):
                        profiles.check_repeat(first, first.read_bytes())
                repeat.unlink()
                with self.assertRaisesRegex(ValueError, "repeat"):
                    profiles.check_repeat(first, first.read_bytes())
                repeat.hardlink_to(original)
                with self.assertRaisesRegex(ValueError, "repeat"):
                    profiles.check_repeat(first, first.read_bytes())
                repeat.unlink()
                repeat.write_bytes(data)
            second.write_bytes(b"other ELF")
            with patch.object(profiles, "radio_graph", return_value=()), \
                    patch.object(profiles, "radio_elf", return_value=()), \
                    patch.object(profiles, "reject_false_header"), \
                    patch.object(profiles, "report", side_effect=AssertionError("reported a conflicting pair")):
                with self.assertRaisesRegex(ValueError, "repeat"):
                    profiles.radio("signed", first.parent)

    def test_signed_budget_rejects_random_replay_key(self):
        import struct
        values = {"__gatt_release_sequence": 2}
        for i, word in enumerate(struct.unpack("<4I", b"FR8029D EVB test")):
            values[f"__gatt_release_class_{i}"] = word
        key = profiles.reference.SIGNED_KEY
        # Maintenance bytes from the bare-metal peripheral slot A reference build.
        ad = b"\x02\x01\x06\x0a\x09FR29-XN01\x0b\xff\xff\xff"+profiles.reference.SIGNED_DEVICE
        payload = key + bytes.fromhex("c80ee745eace") + ad
        profiles.check_release(values, payload, False, False, False, "a")
        for wrong in (payload[:-1]+b"x", payload.replace(b"FR29-XN01", b"FR29-RTOS"), payload+ad):
            with self.assertRaisesRegex(ValueError, "advertisement"):
                profiles.check_release(values, wrong, False, False, False, "a")
        for changed in (b"\x04" + bytes(64), payload+key, payload[1:]):
            with self.assertRaisesRegex(ValueError, "budget public key"):
                profiles.check_release(values, changed, False, False, False, "a")
        for rtos, dual, slot in ((True, False, "a"), (False, True, "a"), (False, False, "b")):
            with self.assertRaisesRegex(ValueError, "maintenance address"):
                profiles.check_release(values, payload, False, rtos, dual, slot)
        with self.assertRaisesRegex(ValueError, "release class"):
            profiles.check_release(dict(values, __gatt_release_class_0=0), payload, False, False, False, "a")

    def test_signed_fixture_exports_only_the_reviewed_public_point(self):
        import hashlib
        import sys
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, "argv", ["profile_budget.py", "signed-key", tmp]):
            profiles.main()
            public = Path(tmp)/"public.sec1"
            self.assertEqual(list(Path(tmp).iterdir()), [public])
            point = public.read_bytes()
            self.assertEqual((len(point), point[0]), (65, 4))
            self.assertEqual(hashlib.sha256(point).hexdigest(),
                             "d0ea3e8f348efd269a3ecc0f6637f443148c0448088ed19aea3c2980f59ba3b0")
            with self.assertRaises(FileExistsError):
                profiles.main()
            self.assertEqual(public.read_bytes(), point)

    def test_missing_digest_case_blocks_before_measurement(self):
        with patch.dict(profiles.D):
            del profiles.D["ota-dle"]
            with patch.object(profiles, "radio_graph", side_effect=AssertionError("started incomplete group")):
                with self.assertRaisesRegex(ValueError, "matrix"):
                    profiles.radio("digest", None)

    def test_candidate_generation_is_not_a_filename(self):
        reference = b"DPAB" + bytes([2, 0, 1, 1, 2, 0, 0, 0, 17, 0, 0, 0]) + b"MoteFR8029DP-EV1"
        payload = bytes(268) + reference
        profiles.check_release({}, payload, True, False, False, "b")
        for changed in (payload[:-1], payload.replace(bytes([17]), bytes([16]))):
            with self.assertRaisesRegex(ValueError, "sequence"):
                profiles.check_release({}, changed, True, False, False, "b")
        with self.assertRaisesRegex(ValueError, "identity"):
            profiles.check_release({}, payload, True, True, False, "b")
        for values in ({}, {"__gatt_release_sequence": 1}):
            with self.assertRaisesRegex(ValueError, "sequence"):
                profiles.check_release(values, b"", False, False, False, "b")

    def test_version_line_precedes_separate_budget_table(self):
        import io
        import sys
        from contextlib import redirect_stdout
        versions = {k: "1.2.3" for k in ("rustc", "cargo", "clang", "rust-lld")}
        with patch.object(sys, "argv", ["profile_budget.py", "signed", "."]), \
                patch.object(profiles, "toolchain", return_value=versions), \
                patch.object(profiles, "radio"), patch.object(profiles, "emit_budgets"), patch("scripts.assurance.receipt"), \
                redirect_stdout(io.StringIO()) as out:
            profiles.main()
        self.assertIn("rust-lld 1.2.3\n\n| Profile |", out.getvalue())

    def test_slot_b_needs_its_own_budget_and_feature(self):
        for table, key, group in ((profiles.D_B, "signed-dual", "signed"),
                                  (profiles.D_B, "ota", "digest"), (profiles.DP_B, "dual", "dp")):
            with patch.dict(table), self.assertRaisesRegex(ValueError, "matrix"):
                del table[key]
                profiles.radio(group, None)
        with self.assertRaisesRegex(ValueError, "features"):
            profiles.report("digest", ("fr8029d", "bare", "ota", "b"),
                            ("boot-slot-a", "ble-gatt-ota-ab"), b"", (), ())

    def test_exact_profile_keys(self):
        from scripts.acceptance import MATRIX, verify_group
        self.assertEqual({k: len(v) for k, v in MATRIX.items()},
                         {"services": 64, "signed": 8, "digest": 16, "dp": 8, "mh": 14})
        from itertools import combinations
        from devices.scripts.firmware_budget import PROFILES
        options = ("resources", "logging", "diagnostics")
        expected = {item for n in range(4) for item in combinations(options, n)}
        self.assertCountEqual(PROFILES, expected)
        for chip in ("fr8026d", "fr8029d", "fr8029dp", "mh1902t"):
            for runtime in ("bare", "freertos"):
                actual = [s for c, r, s in MATRIX["services"] if (c, r) == (chip, runtime)]
                self.assertCountEqual(actual, expected)
        for group, keys in MATRIX.items():
            rows = list(keys)
            verify_group(group, rows)
            for bad in [rows[1:], rows + rows[:1], rows[1:] + rows[1:2],
                        [("wrong", "bare", "dual"), *rows[1:]]]:
                with self.subTest(group=group), self.assertRaisesRegex(ValueError, "matrix"):
                    verify_group(group, bad)

    def test_mislabelled_dp_rows_are_rejected(self):
        from pathlib import Path
        # Stub the reader, including the real budget's e_flags counterexample.
        header = bytes(52)
        def sizes(_path, blob, *_):
            if blob != header:
                self.assertEqual(blob, bytes(36) + bytes([8]) + bytes(15))
                raise ValueError("expected ARM ELF32 soft-float executable")
            return 100, 100, 1, 0, 0, dict(free=1, largest_gap=1, offsets={})

        with (patch.object(profiles, "radio_graph", return_value=["peripheral"]),
              patch.object(profiles, "radio_elf", side_effect=sizes),
              patch.object(Path, "read_bytes", return_value=header), patch("builtins.print")):
            with self.assertRaisesRegex(ValueError, "matrix"):
                profiles.radio("dp", Path("."))

    def test_wrong_runtime_in_service_report(self):
        from scripts.acceptance import MATRIX, verify_services
        rows = [dict(chip=c, runtime=r, services=list(s))
                for c, r, s in MATRIX["services"]]
        verify_services(rows)
        for item in rows:
            if len(item["services"]) in (0, 3):
                original = item["services"]
                item["services"] = [",".join(original)]
                with self.assertRaises(ValueError):
                    verify_services(rows)
                item["services"] = original
        rows[0]["runtime"] = "invalid"
        with self.assertRaises(ValueError):
            verify_services(rows)


class ProductTests(unittest.TestCase):
    def test_product_limits_and_reservations(self):
        from scripts.acceptance import product
        baseline = dict(flash=90, static_ram=40, msp=16, tasks=32)
        limits = dict(flash=100, static_ram=55, msp=30, tasks=48)
        config = dict(limit=limits, baseline=baseline, growth={k: 10 for k in limits},
                      minimum=dict(msp=16, tasks=32))
        measured = dict(flash=100, static_ram=50, msp=16, tasks=32, elf_sha256="b"*64)
        policy = {"app-rtos": config}
        product(policy, {"app-rtos": measured})
        for key, value in (("flash", 101), ("static_ram", 51), ("msp", 15), ("tasks", 31),
                           ("msp", 27), ("flash", True), ("tasks", 32.0), ("elf_sha256", "wrong")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                product(policy, {"app-rtos": dict(measured, **{key: value})})
        for bad in ({}, {"app": measured}, {"app-rtos": measured, "extra": measured}):
            with self.assertRaises(ValueError):
                product(policy, bad)
        for key in limits:
            # The absolute limit binds here, with room left in the growth allowance.
            config["growth"][key] = 50
            product(policy, {"app-rtos": dict(measured, **{key: limits[key]})})
            with self.assertRaisesRegex(ValueError, key):
                product(policy, {"app-rtos": dict(measured, **{key: limits[key]+1})})
            config["growth"][key] = 10
        config["minimum"]["tasks"] = 0
        measured["tasks"] = 0
        product(policy, {"app-rtos": measured})


class ProbeTests(unittest.TestCase):
    def test_unrelated_failure_cannot_satisfy_negative_probe(self):
        from scripts.sdk_probe import outcome
        import subprocess
        for rc, out, err in [(0, "", "stale object"), (1, "", "unrelated"), (1, "stale object", "")]:
            with self.assertRaises(ValueError):
                outcome(subprocess.CompletedProcess([], rc, out, err), error="stale object")
        outcome(subprocess.CompletedProcess([], 42, "", "stale object before read\n"), error="stale object")
        for rc, out, err in [(1, "", "stale object"), (42, "read", "stale object before read\n"),
                             (42, "", "runtime error: stale object before read\n")]:
            with self.assertRaises(ValueError):
                outcome(subprocess.CompletedProcess([], rc, out, err), error="stale object")
        with self.assertRaises(ValueError):
            outcome(subprocess.CompletedProcess([], 101, "", "other error: stale ABI"), error="stale ABI")
        with self.assertRaises(ValueError) as failure:
            outcome(subprocess.CompletedProcess([], 1, "", "/private/fixture"), expected="ok")
        self.assertNotIn("/private", str(failure.exception))
        with self.assertRaises(ValueError):
            outcome(subprocess.CompletedProcess([], 0, "2 200 1", ""), expected="1 100 1")


class PowerTests(unittest.TestCase):
    def test_stop_pending_dma_and_shared_rail(self):
        from scripts.contract_review import power
        trace = ["on", "open:A", "open:B", "dma:A", "stop:A", "arm", "blocked",
                 "idle:A", "dma:B", "ignored:A", "complete:B", "idle:B", "stop:B", "off"]
        self.assertEqual(power(trace), {"blocked": 1, "ignored": 1, "recovered": 0, "stopped": 2})
        for idx, action in [(6, "sleep"), (7, "off"), (9, "complete:A"), (9, "open:A"),
                            (8, "off"), (7, "stop:A"), (10, "idle:B")]:
            with self.subTest(action=action), self.assertRaises(ValueError):
                power(trace[:idx]+[action]+trace[idx+1:])
        with self.assertRaises(ValueError):
            power(["on", "open:A", "dma:A", "stop:A", "off"])
        with self.assertRaises(ValueError):
            power(["on", "open:A", "open:B", "stop:A", "off", "stop:B"])

    def test_first_illegal_event_blocks_the_trace(self):
        from scripts.contract_review import power
        failed = "on open:A arm sleep irq restore_failed "
        for prefix, forbidden in [
            ("on open:A open:B stop:A ", "off"),
            ("on open:A stop:A ", "open:A"),
            ("on open:A open:B dma:A ", "dma:B"),
            ("on open:A open:B dma:A stop:A ", "dma:B"),
            ("on open:A dma:A stop:A ", "off"),
            ("on open:A dma:A ", "idle:A"),
            ("on open:A dma:A arm ", "sleep"),
            ("on open:A dma:A complete:A arm ", "sleep"),
            ("on open:A dma:A stop:A arm ", "sleep"),
            ("on open:A arm irq ", "sleep"),
            (failed, "open:B"), (failed, "dma:A"), (failed, "stop:A"), (failed, "ack")
        ]:
            events = (prefix + forbidden).split()
            with self.subTest(events=events), self.assertRaisesRegex(ValueError, f"at event {len(events)}$"):
                power(events)

    def test_sleep_race_and_failed_restore(self):
        from scripts.contract_review import power
        trace = ["on", "open:A", "arm", "irq", "blocked", "ack", "arm", "sleep",
                 "irq", "restore_failed", "arm", "blocked", "restored", "ack", "dma:A",
                 "complete:A", "idle:A", "stop:A", "off"]
        self.assertEqual(power(trace), {"blocked": 2, "ignored": 0, "recovered": 1, "stopped": 1})
        for idx, action in [(4, "sleep"), (9, "ack"), (10, "dma:A"), (10, "off"),
                            (10, "stop:A"), (11, "sleep"), (13, "restored")]:
            with self.subTest(action=action), self.assertRaises(ValueError):
                power(trace[:idx]+[action]+trace[idx+1:])
        for bad in [trace[:10], trace[:-1], ["on", "open:A", "stop:A", "irq", "off"],
                    ["on", "open:A", "arm", "irq", "irq", "blocked", "ack", "stop:A", "off"]]:
            with self.assertRaises(ValueError):
                power(bad)


class GateTests(unittest.TestCase):
    def test_all_budget_groups_and_probes_are_scheduled(self):
        steps = [s.strip() for s in (profiles.ROOT / ".github/workflows/check.yml").read_text().splitlines()]
        for command in ('make peripheral-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"',
                        'make firmware-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"',
                        'run: make sdk-sanitize power-replay', 'run: make callback-miri'):
            self.assertEqual(steps.count(command), 1)

    def test_role_specific_checks_do_not_disappear(self):
        from scripts.guide_cases import coverage
        mapping = coverage()
        self.assertEqual(sum(map(len, mapping.values())), 44)
        for name, required in (("architecture", "cannot_import_a_device"),
                               ("module-manager", "order_and_exclusivity"),
                               ("no-std", "rejects_std_or_alloc"), ("display-input", "coordinate_map"),
                               ("display-input", "cancel_for_retry"), ("port-contract", "failed_restore")):
            self.assertTrue(any(required in entry for entry in mapping["embedded-" + name]))

    def test_power_fixture(self):
        import json
        from scripts.contract_review import power
        events = json.loads((profiles.ROOT / "scripts/probes/power-example.json").read_text())
        self.assertEqual(power(events), dict(blocked=3, ignored=1, recovered=1, stopped=2))

    def test_miri_is_offline_and_never_calls_native_build(self):
        from scripts import sdk_probe
        import subprocess
        with patch("builtins.print"), patch.object(sdk_probe, "native") as native, patch.object(
                sdk_probe.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "1 100 1", "")) as run:
            sdk_probe.sdk_switch("miri")
            native.assert_not_called()
            self.assertIn("--offline", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["env"]["CARGO_NET_OFFLINE"], "true")
