"""Negative controls for offline delivery and firmware profile evidence."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import assurance, contract_review, delivery
from scripts.python_cases import fixture_git_env


class IdentityTests(unittest.TestCase):
    def test_foreign_history_cannot_prove_an_upgrade(self):
        with patch.dict(os.environ, GIT_ALLOW_PROTOCOL="file", GIT_CONFIG_COUNT="1",
                        GIT_CONFIG_KEY_0="core.bare", GIT_CONFIG_VALUE_0="true"):
            child = delivery.git_env()
            self.assertEqual(child.get("GIT_ALLOW_PROTOCOL"), "")
            self.assertEqual(child.get("GIT_NO_LAZY_FETCH"), "1")
            self.assertNotIn("GIT_CONFIG_COUNT", child)
            self.assertEqual(os.environ["GIT_ALLOW_PROTOCOL"], "file")
        with tempfile.TemporaryDirectory() as tmp:
            env = fixture_git_env(tmp)
            parent, target = Path(tmp) / "caller", Path(tmp) / "product"

            def git(*args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                     "-c", "commit.gpgSign=false", *args], cwd=tmp, env=env, text=True, timeout=30).strip()

            for folder in (parent, target):
                git("init", "-q", "--template=", folder)
            git("-C", parent, "commit", "--allow-empty", "-qm", "before")
            git("-C", parent, "commit", "--allow-empty", "-qm", "after")
            old, new = git("-C", parent, "rev-parse", "HEAD^", "HEAD").splitlines()
            caller = parent / ".git"
            for context in (dict(GIT_DIR=str(caller), GIT_WORK_TREE=str(parent)),
                            dict(GIT_COMMON_DIR=str(caller)),
                            dict(GIT_OBJECT_DIRECTORY=str(caller / "objects")),
                            dict(GIT_ALTERNATE_OBJECT_DIRECTORIES=str(caller / "objects"))):
                with self.subTest(context=list(context)), patch.dict(os.environ, dict(env, **context), clear=True):
                    delivery.framework_history(parent, old, new)
                    with self.assertRaisesRegex(ValueError, "framework fast-forward"):
                        delivery.framework_history(target, old, new)
                    with self.assertRaisesRegex(ValueError, "product fast-forward"):
                        delivery.product_history(target, {"artifact": {"product_revision": old}},
                                                {"artifact": {"product_revision": new}})
                    for key, value in context.items():
                        self.assertEqual(os.environ[key], value)

            # An alternate index can hide a staged change with a clean worktree.
            for name in ("Cargo.toml", "Cargo.lock", "main.rs"):
                (target / name).write_text("original")
            git("-C", target, "add", ".")
            git("-C", target, "commit", "-qm", "source")
            artifact = dict(source="main.rs", product_revision=git("-C", target, "rev-parse", "HEAD"))
            delivery.product_checkout(target, artifact)
            clean_index = parent / "clean.index"
            clean_index.write_bytes((target / ".git/index").read_bytes())
            (target / "main.rs").write_text("modified")
            git("-C", target, "add", "main.rs")
            (target / "main.rs").write_text("original")
            with patch.dict(os.environ, GIT_INDEX_FILE=str(clean_index)):
                with self.assertRaisesRegex(ValueError, "unmatched product checkout"):
                    delivery.product_checkout(target, artifact)

    def test_history_checks_in_commit_hooks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            env = dict(fixture_git_env(root), PYTHONPATH=str(delivery.ROOT), TEST_PYTHON=sys.executable)
            main, linked = root / "main", root / "linked tree"

            def git(cwd, *args):
                return subprocess.check_output(
                    ["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                     "-c", "commit.gpgSign=false", *args], cwd=cwd, env=env, stderr=subprocess.PIPE, timeout=60)

            git(root, "init", "-q", "--template=", str(main))
            git(main, "commit", "-qm", "base", "--allow-empty")
            git(main, "config", "extensions.worktreeConfig", "true")
            git(main, "worktree", "add", "-q", "--detach", str(linked), "HEAD")
            configs = [main / ".git/config"]
            for tree in (main, linked):
                git(tree, "config", "--worktree", "fixture.owner", tree.name)
                admin = Path(os.fsdecode(git(tree, "rev-parse", "--absolute-git-dir").strip()))
                configs.append(admin / "config.worktree")
                for name in ("selected", "reserved"):
                    (tree / name).write_text(tree.name + "/" + name)
                git(tree, "add", "selected", "reserved")
                (tree / "reserved").write_text("unstaged " + tree.name)
            hook = main / ".git/hooks/pre-commit"
            hook.parent.mkdir(exist_ok=True)
            # Exercise the two real cases without recursively running make check.
            hook.write_text(
                '#!/bin/sh\nset -eu\n'
                'GIT_INDEX_FILE=$(git rev-parse --path-format=absolute --git-path index)\n'
                'export GIT_INDEX_FILE\n'
                '"$TEST_PYTHON" -B -m unittest '
                'scripts.tests.test_assurance.ProbeAndHistoryTests.test_product_history_independent_of_framework '
                'scripts.tests.test_profiles.IdentityTests.test_framework_history_real_git\n'
                'echo checked > "$TEST_RECEIPT"\n', newline="\n")
            hook.chmod(0o755)
            validator = hook.with_name("commit-msg")
            validator.write_text('#!/bin/sh\nexec "$TEST_PYTHON" -B -m scripts.commit_message "$1"\n', newline="\n")
            validator.chmod(0o755)
            before = [path.read_bytes() for path in configs]
            for tree, peer in ((main, linked), (linked, main)):
                with self.subTest(tree=tree.name):
                    receipt = root / (tree.name + ".ok")
                    env["TEST_RECEIPT"] = str(receipt)
                    head = git(tree, "rev-parse", "HEAD")
                    index = git(tree, "ls-files", "--stage", "-z")
                    expected = git(tree, "write-tree")
                    peer_head = git(peer, "rev-parse", "HEAD")
                    peer_index = git(peer, "ls-files", "--stage", "-z")
                    self.assertTrue(git(peer, "diff", "--cached", "--name-only"))

                    def assert_isolated():
                        self.assertEqual([path.read_bytes() for path in configs], before)
                        self.assertEqual(git(peer, "rev-parse", "HEAD"), peer_head)
                        self.assertEqual(git(peer, "ls-files", "--stage", "-z"), peer_index)
                        for folder in (tree, peer):
                            self.assertEqual((folder / "reserved").read_text(), "unstaged " + folder.name)
                        self.assertEqual(receipt.read_text().strip(), "checked")
                        receipt.unlink()

                    with self.assertRaises(subprocess.CalledProcessError) as refused:
                        git(tree, "commit", "-qm", "invalid subject")
                    assert_isolated()
                    self.assertIn(b"Conventional Commits", refused.exception.stderr)
                    self.assertEqual(git(tree, "rev-parse", "HEAD"), head)
                    self.assertEqual(git(tree, "ls-files", "--stage", "-z"), index)

                    git(tree, "commit", "-qm", "test: partial", "--only", "--", "selected")
                    assert_isolated()
                    self.assertEqual(git(tree, "ls-tree", "--name-only", "HEAD"), b"selected\n")
                    self.assertEqual(git(tree, "diff", "--cached", "--name-only"), b"reserved\n")
                    self.assertEqual(git(tree, "ls-files", "--stage", "-z"), index)

                    git(tree, "commit", "-qm", "test: remaining")
                    assert_isolated()
                    self.assertEqual(git(tree, "rev-parse", "HEAD^{tree}"), expected)
                    self.assertEqual(git(tree, "status", "--porcelain"), b" M reserved\n")
                    # The first caller becomes the peer with its own staged edit.
                    if tree == main:
                        git(tree, "add", "reserved")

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
            env = fixture_git_env(root)
            def git(*args):
                return subprocess.check_output(["git", "-c", "user.name=local", "-c", "user.email=t@example.org",
                    "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", *args],
                    cwd=root, env=env, text=True).strip()
            git("init", "-q", "--template=")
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
        with patch.dict(dp.CASES, {"sample": sha256(b"a").hexdigest()}), patch.dict(dp.CASE_NAMES, {"sample": [["a"]]}):
            dp.tests(first, (1,), "sample")
            for output in ("", first+first, first.replace("test a", "test b"), first.splitlines()[1],
                           first.replace("0 ignored", "1 ignored")):
                with self.assertRaises(ValueError):
                    dp.tests(output, (1,), "sample")
            duplicate = "test a ... ok\n" + first.replace("1 passed", "2 passed")
            with self.assertRaisesRegex(ValueError, "partial"):
                dp.tests(duplicate, (2,), "sample")

    @patch("scripts.profile_checks.inspect")
    def test_resolved_cargo_flags_bind_runtime_and_packet_length(self, inspect):
        from scripts import device_profiles as dp
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "probe"
            path.write_bytes(b"isolated Cargo metadata test")
            record = dict(reason="compiler-artifact", target=dict(kind=["bin"], name="probe"),
                          features=sorted(dp.profile_checks.firmware_features("secure_gatt", "bare-short")), executable=str(path), fresh=False,
                          profile=dict(test=False, debug_assertions=False))
            def output():
                return json.dumps(record)+"\n"+json.dumps(dict(reason="build-finished", success=True))
            def check(key):
                return dp.image(output(), path, "wearable-secure-probe", "secure_gatt", key)
            check("bare-short")
            inspect.assert_called_once()
            for extra in ("logging", "diagnostics", "resources", "ble-central-board"):
                record["features"].append(extra)
                with self.assertRaises(ValueError):
                    check("bare-short")
                record["features"].pop()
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

    @patch("scripts.profile_checks.inspect")
    def test_stig_requires_own_binary_and_matching_features(self, inspect):
        from scripts import device_profiles as dp
        with tempfile.TemporaryDirectory(prefix="has space ") as tmp:
            path = Path(tmp) / "fr8026d-ble"
            path.write_bytes(b"isolated Cargo metadata test")
            artifact = dict(reason="compiler-artifact", target=dict(kind=["bin"], name=path.name),
                            features=sorted(dp.profile_checks.firmware_features("fr26", "stig-bare-short")), executable=str(path),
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


class AuditTests(unittest.TestCase):
    def test_thirteen_workflow_steps_are_required(self):
        import re
        source = (assurance.ROOT / ".github/workflows/check.yml").read_text()
        assurance.workflow(source)
        for key in ("portable_arm", "i2c_drivers", "controller", "scan", "initiator", "central_probe",
                    "dp_io", "bare_host", "gatt_dle", "rtos", "i2c_probe", "receivers", "vectors"):
            self.assertIn((key+".checked", f"steps.{key}.outputs.checked", "passed"),
                          list(assurance.fields("device-regression")))
            step, = [s for s in re.split(r"(?m)(?=^      - )", source) if f"        id: {key}\n" in s]
            copy = "      - name: Extra run\n" + step.split(f"        id: {key}\n", 1)[1]
            for replacement in ("", step+step, step+copy, step.replace("        run:", "        if: false\n        run:"),
                                step.replace("        run:", "        continue-on-error: true\n        run:"),
                                step.replace("        run: |\n", "        run: |\n          true\n"),
                                step.replace("checked=passed", "missing=passed")):
                with self.subTest(key=key), self.assertRaises(ValueError):
                    assurance.workflow(source.replace(step, replacement))

    def test_case_diff_and_duplicates(self):
        from scripts import device_profiles as dp
        expected = dp.CASE_NAMES["map-tests"][0][0]
        with self.assertRaisesRegex(ValueError, "missing .*"+expected+".*unexpected .*renamed"):
            dp.tests("test renamed ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
                     (1,), "map-tests")
        with self.assertRaisesRegex(ValueError, "duplicate .*repeat"):
            dp.tests("test repeat ... ok\ntest repeat ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
                     (2,), "map-tests")

    def test_missing_inventory_and_hidden_suite_changes(self):
        from scripts import device_profiles as dp
        summary = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;"
        key = "map-tests"
        name = dp.CASE_NAMES[key][0][0]
        with patch.dict(dp.CASE_NAMES):
            del dp.CASE_NAMES[key]
            with self.assertRaisesRegex(ValueError, "inventory"):
                dp.tests(f"test {name} ... ok\n{summary}", (1,), key)
        for reason in ("ignored", "filtered out"):
            with self.assertRaisesRegex(ValueError, "suite 1 missing .*"+name):
                dp.tests(summary.replace("0 "+reason, "1 "+reason), (1,), key)
        with self.assertRaisesRegex(ValueError, "suite 2 missing suite"):
            with patch.dict(dp.CASE_NAMES, {key:[[name], []]}), patch.dict(dp.CASES, {key:dp.case_digest([[name], []])}):
                dp.tests(f"test {name} ... ok\n{summary}", (1,0), key)

    def test_truncated_image(self):
        from scripts import device_profiles as dp
        path = Path("fr8029d-ble-adv")
        with patch.object(Path, "read_bytes", return_value=b"\x7fELF\x01\x01"+bytes(10)+b"\x02\x00\x28\x00"), \
                self.assertRaises(ValueError):
            dp.linked(dict(executable=str(path), fresh=False, profile=dict(test=False, debug_assertions=False)), path, "secure_gatt", "bare-short")

    def test_clause_changes_without_renumbering(self):
        def clauses(text):
            return [(Path("demo.md"), text)]
        old = clauses("**RT-01 建议** A\n\n| RT-02 必须 | A | B |\n**RT-03 必须** removed")
        new = clauses("**RT-01 必须** A\n\n| RT-02 必须 | new | B |\n**RT-04 必须** added")
        self.assertEqual(delivery.policy_changes(old, new),
                         {"added": ["RT-04"], "removed": ["RT-03"], "level": ["RT-01"],
                          "text": ["RT-02"], "links": [], "moved": []})

    def test_hal_and_prose_boundaries(self):
        def diff(a, b):
            return delivery.policy_changes([(Path("old.md"), a)], [(Path("new.md"), b)])
        old = "## HAL-01\n\n**必须** Go `foo`\n<!-- old -->\n~~~\n**RT-99 必须**\n~~~"
        new = "## HAL-01\n\n**建议** Go `bar`\n<!-- new -->"
        self.assertEqual(diff(old, new), dict(moved=["HAL-01"], level=["HAL-01"], text=["HAL-01"], links=[],
                                             added=[], removed=[]))
        self.assertEqual(diff(old, old.replace("old", "new"))["text"], [])

        inserted = old.replace("**必须**", "<!-- context -->\n**必须**")
        self.assertEqual(diff(old, inserted)["text"], [])
        self.assertEqual(diff(old, inserted.replace("必须", "建议"))["level"], ["HAL-01"])
        self.assertEqual(diff(old, old+"\n#tag\nMore")["text"], ["HAL-01"])
        self.assertEqual(diff(old, old+"\n### More\nNext")["text"], [])
        tree = delivery.git_output(delivery.ROOT, "rev-parse", "HEAD^{tree}").strip()
        with self.assertRaisesRegex(ValueError, "commit"):
            delivery.policy_documents(tree)

    def test_single_dependency_closure(self):
        from scripts import profile_checks as pc
        family = assurance.ROOT / "devices/chips/freqchip/fr802x"
        ids = dict(fr8026d_chip="path+"+(family/"fr8026d").as_uri()+"#fr8026d-chip@0.1.0",
                   fr802x_common="path+"+(family/"common").as_uri()+"#fr802x-common@0.1.0")

        def check(graph, kind="lib"):
            pc.single([dict(reason="compiler-artifact", target=dict(name=name, kind=[kind]), features=flags,
                            package_id=ids.get(name,"")) for name, flags in graph.items()], "fr8026d-chip", "pwm")
        graph = dict(fr8026d_chip=["gpio", "pwm", "fr802x-common"], fr802x_common=["gpio", "pwm"])
        check(graph)
        with self.assertRaises(ValueError):
            check(graph, "proc-macro")
        with patch.dict(ids, fr802x_common=ids["fr8026d_chip"]), self.assertRaises(ValueError):
            check(graph)
        for bad in [dict(fr8026d_chip=["pwm"]), graph | dict(fr802x_common=["gpio", "pwm", "saradc"]),
                    graph | dict(moteframe_services=["logging"]), graph | dict(fr8026d_chip=["pwm"])]:
            with self.assertRaises(ValueError):
                check(bad)
        self.assertEqual(pc.single_graph("fr802x-common", "touchkey"),
                         dict(fr802x_common={"touchkey", "gpio", "pmu"}, critical_section=set()))

    def test_radio_and_scheduler_vectors(self):
        import struct
        from scripts import profile_checks as pc
        slots = {11: "SVC_Handler", 14: "PendSV_Handler", 15: "SysTick_Handler",
                 16: "fr29_baseband_irq", 32: "fr29_timer_irq"}
        blob = bytearray(336)
        handlers = {name: 0x10020141+slot*4 for slot, name in slots.items()}
        for slot, name in slots.items():
            struct.pack_into("<I", blob, 16+slot*4, handlers[name])
        pc.check_vectors(blob, 16, handlers.get, True)
        for slot, name in slots.items():
            bad = blob.copy()
            struct.pack_into("<I", bad, 16+slot*4, 0)
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, name):
                pc.check_vectors(bad, 16, handlers.get, True)
            if slot < 16:
                pc.check_vectors(bad, 16, handlers.get, False)

    def test_synthetic_supervisor(self):
        import struct
        from scripts import profile_checks as pc
        tool = pc.reader()
        origin, reset, top, ram = 0x20002000, 0x20002111, 0x20008000, 0x20007000
        blob = bytearray(1536)
        tool.ELF_HEADER.pack_into(blob, 0, bytes.fromhex("7f454c46010101"), 2, 40, 1, reset, 52, 1024,
                                  0x05000200, 52, 32, 2, 40, 9, 1)
        tool.PROGRAM.pack_into(blob, 52, 1, 128, origin, origin, 296, 296, 5, 4)
        tool.PROGRAM.pack_into(blob, 84, 1, 424, ram, origin+296, 4, 4, 6, 4)
        struct.pack_into("<II", blob, 128, top, reset)
        symbols = [(b"Reset_Handler", reset), (b"__stack_bottom", ram+512), (b"__stack_top", top),
                   (b"__vectors", origin), (b"__sdata", ram), (b"__edata", ram+4),
                   (b"__sbss", ram+8), (b"__ebss", ram+8), (b"__sidata", origin+296)]
        strings = b"\0.strtab\0.symtab\0.vectors\0.text\0.data\0.bss\0.ARM.exidx\0.ARM.attributes\0" + b"".join(n+b"\0" for n,_ in symbols)
        blob[432:432+len(strings)] = strings
        tool.SECTION.pack_into(blob, 1064, 1, 3, 0, 0, 432, len(strings), 0, 0, 1, 0)
        tool.SECTION.pack_into(blob, 1104, 9, 2, 0, 0, 640, 160, 1, 1, 4, 16)
        tool.SECTION.pack_into(blob, 1144, strings.index(b".vectors"), 1, 2, origin, 128, 268, 0, 0, 4, 0)
        tool.SECTION.pack_into(blob, 1184, strings.index(b".text"), 1, 6, origin+272, 400, 8, 0, 0, 4, 0)
        tool.SECTION.pack_into(blob, 1224, strings.index(b".data"), 1, 3, ram, 424, 4, 0, 0, 4, 0)
        tool.SECTION.pack_into(blob, 1264, strings.index(b".bss"), 8, 3, ram+8, 428, 0, 0, 0, 8, 0)
        tool.SECTION.pack_into(blob, 1304, strings.index(b".ARM.exidx"), 0x70000001, 0x82,
                               origin+280, 408, 16, 4, 0, 4, 0)

        def put_attributes(image, isa):
            payload = b"\x06\x11\x07M" + isa
            attrs = struct.pack("<BI6sBI", ord("A"), len(payload)+15, b"aeabi\0", 1, len(payload)+5) + payload
            image[808:808+len(attrs)] = attrs
            tool.SECTION.pack_into(image, 1344, strings.index(b".ARM.attributes"), 0x70000003,
                                   0, 0, 808, len(attrs), 0, 0, 1, 0)

        put_attributes(blob, b"\x08\x00\x09\x03")
        for i, (name, value) in enumerate(symbols, 1):
            tool.SYMBOL.pack_into(blob, 640+i*16, strings.index(name), value, 8 if i==1 else 0,
                                  0x12 if i==1 else 0x10, 0, 4 if i==1 else 0xfff1)
        pc.inspect(bytes(blob), "fr26", "boot")
        # Shorten all three lengths consistently. This is missing evidence, not a malformed record.
        for isa in (b"\x08\x00", b"\x09\x03", b""):
            bad = blob.copy()
            put_attributes(bad, isa)
            with self.subTest(isa=isa), self.assertRaisesRegex(ValueError, "ISA"):
                pc.inspect(bytes(bad), "fr26", "boot")
        for offset in [4, 18, 24, 36, 52, 56, 68, 76, 128, 132, 660, 668, 670, 1164, 1240, 1276, 1316, 1320, 1324, 1348, 1364, 808, 825, 827]:
            bad = blob.copy()
            bad[offset] ^= 1
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                pc.inspect(bytes(bad), "fr26", "boot")
        for offset, value in [(92, top-8), (92, origin), (88, 0), (100, 0), (72, 0xffffffff),
                              (676, top-1), (1164, 0)]:
            bad = blob.copy()
            struct.pack_into("<I", bad, offset, value)
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                pc.inspect(bytes(bad), "fr26", "boot")
        with self.assertRaises(ValueError):
            pc.inspect(bytes(blob[:900]), "fr26", "boot")
        with self.assertRaises(ValueError):
            pc.inspect(bytes(blob), "fr26", "freertos-short")


class ReportTests(unittest.TestCase):
    @patch("scripts.doctor.check", return_value=True)
    def test_make_environment(self, check):
        from scripts import acceptance_report as ar
        from scripts.tests.test_verification import local_evidence
        flags = dict(MAKEFLAGS="n", MFLAGS="-n", GNUMAKEFLAGS="-n", MAKEFILES="other.mk", FORCE_COLOR="1")
        with patch.dict(ar.os.environ, flags), patch.object(ar, "fingerprint", return_value=("a","b")), \
                patch.object(ar.subprocess, "run") as runner, patch("builtins.print"), \
                patch.object(ar.doctor, "versions", return_value=local_evidence()["tools"]), \
                patch.object(ar.python_cases, "summary", return_value=local_evidence()["python"]):
            runner.return_value.returncode = 0
            self.assertTrue(ar.local())
            self.assertEqual([c.args[0][-1] for c in runner.call_args_list], list(ar.LOCAL))
            for c in runner.call_args_list:
                self.assertFalse(flags.keys() & c.kwargs["env"].keys())
                self.assertEqual(c.kwargs["env"]["PYTHON_COLORS"], "0")
                self.assertIn("TARGET=thumbv8m.main-none-eabi", c.args[0])
                self.assertIn(f"PYTHON={ar.sys.executable}", c.args[0])
            runner.return_value.returncode = 1
            self.assertFalse(ar.local())

    @patch("scripts.ci_details.details", return_value=(True, "matched"))
    def test_pinned_execution_summary(self, details):
        from scripts import acceptance_report as ar
        revision, source = "a"*40, "f"*64
        run = dict(id=10, event="push", head_branch="main", name="portable-check", run_attempt=2, path=".github/workflows/check.yml",
                   head_sha=revision, html_url=ar.ACTIONS+"10", status="completed", conclusion="success")
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/"run.json").write_text(json.dumps(run))
            from scripts.tests.test_verification import local_evidence
            local = dict(base="c"*40, source=source, checks=dict.fromkeys(ar.LOCAL, "passed"), **local_evidence())
            (folder/"local.json").write_text(json.dumps(local))
            self.assertFalse(ar.report(folder, revision, source)[1])
            for i, name in enumerate(ar.JOBS, 1):
                steps = [dict(name=s, status="completed", conclusion="success") for s in ar.step_names(name)]
                job = dict(id=i, name=name, head_branch="main", workflow_name=run["name"], head_sha=revision, run_id=10, run_attempt=2,
                           steps=steps, status="completed", conclusion="success", html_url=run["html_url"]+f"/job/{i}")
                path = folder/(name+".json")
                path.write_text(json.dumps(job))
            text, passed = ar.report(folder, revision, source)
            self.assertTrue(passed)
            self.assertIn("Hardware and production SDK qualification", text)
            self.assertNotIn("separate MH1902T P1", text)
            details.return_value = False, "incomplete"
            self.assertFalse(ar.report(folder, revision, source)[1])
            details.return_value = True, "matched"
            with self.assertRaises(ValueError):
                ar.report(folder, revision, source, branch="dev")
            device = folder/"device-regression.json"
            original = json.loads(device.read_text())
            for step in original["steps"]:
                if step["name"].startswith("Prepare "):
                    device.write_text(json.dumps(original | dict(steps=[s for s in original["steps"] if s != step])))
                    self.assertFalse(ar.report(folder, revision, source)[1])
            device.write_text(json.dumps(original))
            (folder/"run.json").write_text(json.dumps(run | dict(event="pull_request")))
            with self.assertRaisesRegex(ValueError, "push"):
                ar.report(folder, revision, source)
            (folder/"run.json").write_text(json.dumps(run | dict(conclusion="failure")))
            text, ok = ar.report(folder, revision, source)
            self.assertFalse(ok)
            self.assertIn("completed/failure", text)
            self.assertIn("Overall · incomplete", text)
            (folder/"run.json").write_text(json.dumps(run))
            path.write_text(json.dumps(job | dict(conclusion="skipped", steps=[])))
            text, ok = ar.report(folder, revision, source)
            self.assertFalse(ok)
            self.assertIn("completed/skipped", text)
            self.assertIn("missing · "+steps[0]["name"], text)
            for changes in [dict(head_branch="topic"), dict(run_attempt=1), dict(head_sha="d"*40), dict(run_id=11), dict(id=1)]:
                path.write_text(json.dumps(job | changes))
                with self.assertRaises(ValueError):
                    ar.report(folder, revision, source)
            for subset in (steps[:-1], steps[1:], steps+steps[:1], [steps[0] | dict(conclusion="skipped")]+steps[1:]):
                path.write_text(json.dumps(job | dict(steps=subset)))
                self.assertFalse(ar.report(folder, revision, source)[1])
            with self.assertRaises(ValueError):
                ar.report(folder, revision, "a"*64)
