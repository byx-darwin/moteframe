"""Negative controls for offline delivery and firmware profile evidence."""
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts import assurance, contract_review, delivery


class IdentityTests(unittest.TestCase):
    def test_target_and_attributes_are_independent_inputs(self):
        m3 = ("mh1902t", "thumbv7m-none-eabi", 10, 77, 0x05000200, 0)
        delivery.arm_contract(*m3)
        for chip in ("fr8026d", "fr8029d", "fr8029dp"):
            delivery.arm_contract(chip, "thumbv8m.main-none-eabi", 17, 77, 0x05000200, 0)
        for index, value in ((0, "fr8026d"), (0, "unknown"), (1, "thumbv6m-none-eabi"),
                             (1, "thumbv8m.main-none-eabihf"), (2, 17), (2, None), (3, 65),
                             (4, 0x05400200), (4, 0x05800200), (4, 0x05c00200), (4, 0x05000400), (4, 0x05000600), (4, 0), (5, 1)):
            with self.subTest(index=index, value=value), self.assertRaises(ValueError):
                delivery.arm_contract(*m3[:index], value, *m3[index+1:])

    def test_runtime_and_stack_inventory(self):
        stacks = ["heartbeat_stack", "idle_stack"]
        delivery.runtime_contract("freertos", stacks, stacks, True)
        delivery.runtime_contract("bare", [], [], False)
        for runtime, claimed, found, kernel in [
                ("bare", [], stacks, True), ("bare", [], [], True), ("bare", [], stacks, False),
                ("freertos", stacks[:1], stacks, True), ("freertos", stacks, stacks, False),
                ("freertos", ["notidle_stack"], ["notidle_stack"], True),
                ("freertos", stacks, stacks[:1], True), ("freertos", stacks, stacks*2, True)]:
            with self.subTest(claimed=claimed, found=found), self.assertRaises(ValueError):
                delivery.runtime_contract(runtime, claimed, found, kernel)

    def test_framework_history_real_git(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def git(*args):
                return subprocess.check_output(["git", "-c", "user.name=local", "-c", "user.email=t@example.org",
                    "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args], cwd=root, text=True).strip()
            git("init", "-q")
            def commit(name):
                git("commit", "--allow-empty", "-qm", name)
                return git("rev-parse", "HEAD")
            (root/"docs/standards").mkdir(parents=True)
            (root/"docs/standards/downstream.md").write_text("**DS-01 required**\n**DS-02 required**\n")
            git("add", "docs/standards/downstream.md")
            base = commit("base")
            first = commit("first")
            git("checkout", "-qb", "other", base)
            second = commit("second")
            delivery.framework_history(root, first, first)
            delivery.framework_history(root, base, first)
            for before, after in [(first, base), (first, second), ("f"*40, second)]:
                with self.subTest(before=before), self.assertRaises(ValueError):
                    delivery.framework_history(root, before, after)
            # Exercise the product entry too. No artifact or product history is needed
            # for a fork of the framework to be rejected.
            product = root/"consumer"
            product.mkdir()
            (product/"Cargo.toml").write_text('[[bin]]\nname="demo"\n')
            lock = product/"Cargo.lock"
            lock.write_text('[[package]]\nname="demo"\n')
            for filename, rev in (("previous", first), ("current", second)):
                rules = {key: dict(source="downstream.md", scope="demo", mode="inherit", evidence=filename)
                         for key in ("DS-01", "DS-02")}
                (product/filename).write_text(json.dumps(dict(bin="demo", revision=rev, rules=rules,
                                                              lock_sha256=delivery.digest(lock.read_bytes()))))
            with patch.object(delivery, "ROOT", root), self.assertRaisesRegex(ValueError, "fast-forward"):
                delivery.downstream(product/"current", "demo", previous=product/"previous", framework=root)

            # Both objects are present but the parent link is unavailable.
            (root/".git/shallow").write_text(second+"\n")
            with self.assertRaises(ValueError):
                delivery.framework_history(root, base, second)


class BehaviorTests(unittest.TestCase):
    def test_joint_refusal_precedence(self):
        trace = ("start rejected:a ready arm sleep rejected:b irq restore_failed rejected:c "
                 "restored ack post:x post:y rejected:d stopping rejected:e dispatch:x done:x "
                 "dispatch:y done:y off")
        report = contract_review.joint(trace.split())
        self.assertEqual(report["overflow"], 1)
        self.assertEqual(report["rejected"], 5)
        self.assertEqual(report["reasons"], dict(not_ready=1, sleeping=2, full=1, stopping=1))

    def test_full_at_stop_does_not_count_as_capacity_loss(self):
        for when, stop, full in (("stopping rejected:z", 1, 0), ("rejected:z stopping", 0, 1)):
            report = contract_review.joint(("start ready post:x post:y " + when +
                                            " dispatch:x done:x dispatch:y done:y off").split())
            self.assertEqual(report["overflow"], full)
            self.assertEqual(report["rejected"], 1)
            self.assertEqual(report["reasons"], dict(not_ready=0, sleeping=0, stopping=stop, full=full))

    def test_provider_order_does_not_recommend_a_cycle(self):
        app = {"needs": ["spi"]}
        for spec, message in [
                ({"app": app}, "select a provider"),
                ({"app": app | {"provides": ["spi"]}}, "self-dependency"),
                ({"app": app, "sensor": {"provides": ["spi"]}}, "start sensor before app"),
                ({"app": app, "board": {"after": ["app"]},
                  "sensor": {"after": ["board"], "provides": ["spi"]}}, "reverse ordering")]:
            with self.assertRaisesRegex(ValueError, message):
                delivery.startup(spec, list(spec))

    def test_actionable_errors(self):
        graph = {"app": {"requires": ["sensor"]}, "sensor": {"requires": ["bus"]}, "bus": {}}
        with self.assertRaisesRegex(ValueError, "app -> sensor -> bus"):
            delivery.startup(graph, ["sensor", "app"])
        for field, message in (("pins", "P0"), ("provides", "P0")):
            with self.assertRaisesRegex(ValueError, "P0.*adc.*pwm"):
                delivery.startup({"adc": {field: ["P0"]}, "pwm": {field: ["P0"]}}, ["pwm", "adc"])
        with self.assertRaisesRegex(ValueError, "adc.*excludes.*pwm"):
            delivery.startup({"adc": {"excludes": ["pwm"]}, "pwm": {}}, ["adc", "pwm"])

    def test_consumer_must_run_both(self):
        good = ["debug consumer passed\n", "release consumer passed\n"]
        with patch.object(assurance, "run_consumer", side_effect=good) as probe:
            assurance.consumers()
            self.assertEqual([c.args[0] for c in probe.call_args_list], ["debug", "release"])
        for output in ("", good[0], good[1]*2, "skipped\n"):
            with patch.object(assurance, "run_consumer", side_effect=[good[0], output]), self.assertRaises(ValueError):
                assurance.consumers()

    def test_actual_library_profile_must_match_consumer(self):
        for profile in ("debug", "release"):
            release = profile == "release"
            records = []
            for name in sorted(n.replace("-", "_") for n in assurance.PORTABLE):
                records.append(dict(reason="compiler-artifact", target=dict(name=name),
                                    filenames=[f"/target/{profile}/lib{name}.rlib"],
                                    profile=dict(test=False, opt_level="s" if release else "0",
                                                 debug_assertions=not release)))
            with patch.object(assurance, "cargo", side_effect=lambda *args: "\n".join(map(json.dumps, records))) as cargo, \
                    patch.object(subprocess, "run") as rustc, patch.object(subprocess, "check_output"):
                assurance.run_consumer(profile)
                self.assertEqual("--release" in cargo.call_args.args, release)
                for flag in ("-Copt-level=s", "-Cdebug-assertions=no", "-Clto", "-Cpanic=abort"):
                    self.assertEqual(flag in rustc.call_args.args[0], release)
                for override in (dict(debug_assertions=release), dict(opt_level="3"), dict(test=True)):
                    original = records[0]["profile"]
                    records[0]["profile"] = original | override
                    with self.assertRaises(ValueError):
                        assurance.run_consumer(profile)
                    records[0]["profile"] = original
                rustc.assert_called_once()


GROUPS = ("central", "fr26", "mic1", "secure_gatt", "touch", "m4")


class ProfileTests(unittest.TestCase):
    def test_all_six_need_independent_receipts(self):
        text = (assurance.ROOT / ".github/workflows/check.yml").read_text()
        assurance.workflow(text)
        for name in GROUPS:
            cmd = f"python3 -B scripts/assurance.py profile {name}"
            with self.subTest(name=name):
                self.assertIn((name+".checked", f"steps.{name}.outputs.checked", "passed"),
                              list(assurance.fields("device-regression")))
                self.assertEqual(text.count(cmd+"\n"), 1)
                for change in ("true", cmd+" || true", cmd+"\n        continue-on-error: true"):
                    with self.assertRaises(ValueError):
                        assurance.workflow(text.replace(cmd+"\n", change+"\n"))

    def test_partial_and_wrong_profile_rejected(self):
        from scripts import device_profiles as dp
        for name in GROUPS:
            rows = list(dp.EXPECTED[name])
            dp.verify(name, rows)
            for bad in ([], rows[:-1], rows+rows[:1], rows[:-1]+rows[:1]):
                with self.subTest(group=name), self.assertRaises(ValueError):
                    dp.verify(name, bad)
        with patch.object(dp, "execute", return_value=[]), patch.object(assurance, "receipt") as emit:
            with self.assertRaises(ValueError):
                assurance.profile("secure_gatt")
            emit.assert_not_called()

    def test_no_empty_or_partial_rust_runs(self):
        from scripts import device_profiles as dp
        first = "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n"
        with patch.dict(dp.CASES, {"sample": sha256(b"a").hexdigest()}):
            dp.tests(first, (1,), "sample")
            for output in ("", first+first, first.replace("test a", "test b"), first.splitlines()[1],
                           first.replace("0 ignored", "1 ignored")):
                with self.assertRaises(ValueError):
                    dp.tests(output, (1,), "sample")
            duplicate = "test a ... ok\n" + first.replace("1 passed", "2 passed")
            with self.assertRaisesRegex(ValueError, "partial"):
                dp.tests(duplicate, (2,), "sample")

    def test_resolved_cargo_flags_bind_runtime_and_packet_length(self):
        from scripts import device_profiles as dp
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "probe"
            path.write_bytes(b"\x7fELF\x01\x01"+bytes(10)+b"\x02\x00\x28\x00")
            record = dict(reason="compiler-artifact", target=dict(kind=["bin"], name="probe"),
                          features=["wearable-secure-probe", "ble-gatt-xip"], executable=str(path), fresh=False,
                          profile=dict(test=False, debug_assertions=False))
            def output():
                return json.dumps(record)+"\n"+json.dumps(dict(reason="build-finished", success=True))
            def check(key):
                return dp.image(output(), path, "wearable-secure-probe", "secure_gatt", key)
            check("bare-short")
            for wrong in ("freertos-short", "bare-long", "freertos-long"):
                with self.assertRaises(ValueError):
                    check(wrong)
            record["features"].extend(["ble-gatt-dle", "ble-gatt-freertos"])
            check("freertos-long")
            record["executable"] += ".old"
            with self.assertRaises(ValueError):
                check("freertos-long")

    def test_every_subcase_is_required(self):
        from scripts import device_profiles as dp
        self.assertEqual(len([k for k in dp.EXPECTED["fr26"] if "/" in k]), 25)
        for group, expected in dp.EXPECTED.items():
            for missing in expected:
                with self.subTest(missing=missing), patch.object(dp, "execute", return_value=set(expected)-{missing}), \
                        patch.object(assurance, "receipt") as emit, self.assertRaises(ValueError):
                    assurance.profile(group)
                emit.assert_not_called()

    def test_single_features_have_an_independent_inventory(self):
        from scripts import device_profiles as dp
        actual = [pkg+"/"+feature for pkg, options in dp.SINGLES.items() for feature in options]
        self.assertEqual(len(set(actual)), 25)
        other = [key for key in dp.EXPECTED["fr26"] if "/" not in key]
        dp.verify("fr26", other+actual)
        for substitute in ("fr8026d-chip/gpio", "fr8026d-chip/i2c"):
            changed = [substitute if item == "fr8026d-chip/ota" else item for item in actual]
            with self.assertRaises(ValueError):
                dp.verify("fr26", other+changed)

    def test_stig_requires_own_binary_and_matching_features(self):
        from scripts import device_profiles as dp
        with tempfile.TemporaryDirectory(prefix="has space ") as tmp:
            path = Path(tmp) / "fr8026d-ble"
            path.write_bytes(b"\x7fELF\x01\x01"+bytes(10)+b"\x02\x00\x28\x00")
            artifact = dict(reason="compiler-artifact", target=dict(kind=["bin"], name=path.name),
                            features=["fr8026d-radio", "fr8026d-maintenance"], executable=str(path),
                            profile=dict(test=False, debug_assertions=False), fresh=False)
            def check(**overrides):
                log = json.dumps(artifact | overrides)+"\n"+json.dumps(dict(reason="build-finished", success=True))
                dp.image(log, path, "fr8026d-maintenance", "fr26", "stig-bare-short")
            check()
            for wrong in (dict(executable=str(path)+".old"), dict(features=["fr8026d-radio"]),
                          dict(features=artifact["features"]+["ble-gatt-dle"]), dict(fresh=True)):
                with self.assertRaises(ValueError):
                    check(**wrong)

    def test_no_receipt_on_command_failure_or_optimized_assertions(self):
        for group in GROUPS:
            with patch.object(assurance.device_profiles, "execute", side_effect=RuntimeError), \
                    patch.object(assurance, "receipt") as emit:
                with self.assertRaises(RuntimeError):
                    assurance.profile(group)
                emit.assert_not_called()
                with patch.dict("os.environ", {"PYTHONOPTIMIZE": "1"}), self.assertRaises(ValueError):
                    assurance.profile(group)
                emit.assert_not_called()
