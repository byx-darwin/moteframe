"""Host-only acceptance failures for downstream delivery and OTA image tests."""
import copy
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

from scripts import guide_cases as cases


class Delivery(unittest.TestCase):
    def test_missed_ota_case_is_not_success(self):
        output = "test other ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        for wrong in ("", output, output.replace("1 passed", "0 passed")):
            with self.assertRaises(ValueError):
                cases.verify("expected", wrong)
        self.assertEqual(sum(map(len, cases.OTA.values())), 6)

    def test_all_routes_have_both_outcomes(self):
        from scripts import check_skills
        routes = {Path(p).parent.name for p in check_skills.ROOT_FILES if p.endswith("/SKILL.md")}
        self.assertEqual(set(cases.coverage()), routes)
        self.assertEqual(len(routes), 18)

    def test_order_and_exclusivity(self):
        from scripts.delivery import startup
        graph = {"bus": {"provides": ["i2c"], "pins": ["p1"]},
                 "app": {"requires": ["bus"], "after": ["bus"], "needs": ["i2c"]}}
        self.assertEqual(startup(graph, ["app", "bus"]), ["bus", "app"])
        for field, value in (("pins", ["p1"]), ("excludes", ["bus"]), ("after", ["app"]),
                             ("needs", ["spi"]), ("provides", ["i2c"])):
            bad = copy.deepcopy(graph)
            bad["app"][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                startup(bad, list(bad))
        with self.assertRaises(ValueError):
            startup(graph, ["app"])

    def test_downstream_review_must_follow_framework(self):
        from datetime import date
        from scripts.delivery import check_index, digest, policies
        rules = policies()
        rev = "1" * 40
        today = date(2026, 1, 1)
        rows = {key: dict(source=rules[key], scope="host", mode="inherit", evidence="case-2")
                for key in ("DS-01", "DS-02", "RT-03")}
        record = dict(revision=rev, bin="demo", lock_sha256=digest(b"lock"), rules=rows)

        def validate(index):
            check_index(index, rev, b"lock", "demo", rules, today)

        validate(record)
        rows["RT-03"].update(mode="exception", reviewed=rev, protection="quarantine",
                             reason="legacy", approval="decision-1", expires="2026-02-01", exit="sdk-2")
        validate(record)
        for key, value in [("reviewed", "2" * 40), ("expires", "20260201"), ("expires", str(today)), ("source", "unknown"),
                           ("reason", ""), ("approval", "../secret"), ("mode", "inherit")]:
            bad = copy.deepcopy(record)
            bad["rules"]["RT-03"][key] = value
            with self.assertRaises(ValueError):
                validate(bad)
        for key in ("revision", "bin", "lock_sha256"):
            with self.assertRaises(ValueError):
                validate(dict(record, **{key: "wrong"}))
        del rows["DS-01"]
        with self.assertRaises(ValueError):
            validate(record)

    @unittest.skipIf(sys.version_info < (3, 11), "product TOML needs Python 3.11")
    def test_product_files_and_rollback(self):
        from scripts import delivery
        import json
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rev = delivery.git_output(delivery.ROOT, "rev-parse", "HEAD").strip()
            lock = root / "Cargo.lock"
            lock.write_text('version=4\n[[package]]\nname="demo"\nversion="0.1.0"\n')
            (root / "Cargo.toml").write_text('[[bin]]\nname="demo"\n')
            rules = {key: dict(source="downstream.md", scope="host", mode="inherit", evidence="accept-01")
                     for key in ("DS-01", "DS-02")}
            path = root / "policy.json"
            path.write_text(json.dumps(dict(bin="demo", revision=rev, rules=rules,
                                            lock_sha256=delivery.digest(lock.read_bytes()))))
            delivery.downstream(path, "demo", path)
            previous = root / "previous.json"
            previous.write_text(path.read_text().replace("downstream.md", "bogus.md"))
            with self.assertRaises(ValueError):
                delivery.downstream(path, "demo", previous)
            with self.assertRaises(ValueError):
                delivery.downstream(path, "other")
            lock.write_text(lock.read_text() + "\n")
            with self.assertRaises(ValueError):
                delivery.downstream(path, "demo")

    def test_disabled_peripheral_and_pin_alias(self):
        from scripts import profile_budget as budget
        active = {"mh1902t-bringup": {"spi"}, "mh1902t-chip": {"spi"}}
        self.assertEqual(budget.peripheral_graph(active, ["spi"], False), ["board", "spi"])
        for name in active:
            for port in ("uart1", "uart2"):
                active[name].add(port)
                with self.assertRaises(ValueError):
                    budget.peripheral_graph(active, ["spi"], False)
                active[name].remove(port)
        active["mh1902t-chip"].add("i2c")
        with self.assertRaises(ValueError):
            budget.peripheral_graph(active, ["spi"], False)

    def test_peripheral_runtime_follows_selection(self):
        from scripts import profile_budget as budget
        name = "moteframe-runtime-freertos"
        for rtos in (False, True):
            active = {"mh1902t-bringup": {"freertos"} if rtos else set(), "mh1902t-chip": set()}
            if rtos:
                active[name] = set()
            self.assertEqual(budget.peripheral_graph(active, [], rtos), ["board"])
            with self.assertRaisesRegex(ValueError, "UART"):
                budget.peripheral_graph({**active, "mh1902t-uart-irq": set()}, [], rtos)
            with self.assertRaises(ValueError):
                budget.peripheral_graph(active, [], not rtos)
            if rtos:
                del active[name]
            else:
                active[name] = set()
            with self.assertRaises(ValueError):
                budget.peripheral_graph(active, [], rtos)
        for provider in (name, "mh1902t-uart-irq"):
            with self.assertRaisesRegex(ValueError, "multiple providers"):
                budget.providers(f"{provider} v0.1.0 (one)|\n{provider} v0.1.0 (two)|")

    def test_real_graph_rejects_unexpected_central_and_signature(self):
        from scripts import profile_budget as budget
        graph = {"fr8029d-bringup": {"boot-slot-a"}, "trouble-host": set(), "fr802x-common": set(), "ble-host-trouble": set(),
                 "ble-controller": set(), "moteframe-ota": set(), "fr8029d-chip": set()}
        with patch.object(budget, "graph", return_value=graph):
            budget.radio_graph("ota", False, False, "a")
            with self.assertRaisesRegex(ValueError, "boot-slot"):
                budget.radio_graph("ota", False, False, "b")
            graph["ble-controller"].add("central")
            with self.assertRaises(ValueError):
                budget.radio_graph("ota", False, False, "a")
            graph["ble-controller"].clear()
            graph["fr802x-common"].add("radio-scan")
            with self.assertRaises(ValueError):
                budget.radio_graph("ota", False, False, "a")
            graph["fr802x-common"].clear()
            graph["p256"] = set()
            with self.assertRaises(ValueError):
                budget.radio_graph("ota", False, False, "a")

    def test_new_relative_and_absolute_budget_limits(self):
        from scripts.profile_budget import D, report
        for sample, reason in (((1125, 100, 1, 0, 0), "load: 1125 B exceeds 1124 B"),
                               ((100, 229, 1, 0, 0), "static RAM: 229 B exceeds 228 B"),
                               ((221185, 1, 1, 0, 0), "load: 221185 B exceeds 221184 B")):
            base = (100, 100) if sample[0] < 2000 else (221184, 100)
            with patch.dict(D, ota=(base, base)), self.assertRaisesRegex(ValueError, reason):
                report("digest", ("fr8029d", "bare", "ota", "a"), ("boot-slot-a", "ble-gatt-ota-ab"),
                       b"sample", sample, (100, 100))

    def test_identity_and_reservations(self):
        from scripts import profile_budget as budget
        with self.assertRaisesRegex(ValueError, "host"):
            budget.providers("mh1902t-bringup v1|freertos\nmoteframe-firmware-build v0.1.0|")
        with self.assertRaises(ValueError):
            budget.providers("trouble-host v1|central\ntrouble-host v2|scan")
        diag = dict(sh_addr=4096, sh_size=256)
        self.assertEqual(budget.reservations(False, 4096, diag, None), 256)
        for dp, section, tasks in [(True, diag, None), (True, None, {}), (False, None, None),
                                   (False, dict(diag, sh_size=255), None), (False, dict(diag, sh_addr=0), None)]:
            with self.assertRaises(ValueError):
                budget.reservations(dp, 4096, section, tasks)
        import hashlib
        import struct
        import zlib
        other = b"opposite"
        pin = struct.pack("<II", len(other), zlib.crc32(other)) + hashlib.sha256(other).digest()
        key = b"FR29 layout-v2 maintenance address" + bytes.fromhex("0123456789abcdef")
        address = bytearray(hashlib.sha256(key + pin + bytes(4)).digest()[:6])
        address[-1] |= 192
        budget.check_identity(pin + address, other, "ota", False, "a")
        with self.assertRaises(ValueError):
            budget.check_identity(pin + address, other, "ota", False, "b")
        with self.assertRaises(ValueError):
            budget.check_identity(pin + address, other, "peripheral", False, "a")

    def test_changed_reference_pins_and_omitted_path(self):
        from scripts import profile_budget as budget
        budget.check_ir("8watchdog13start_tracked", ["watchdog"])
        for ir, flags in [("8watchdog5start", ["watchdog"]), ("8watchdog13start_tracked", []),
                          ("", ["pwm"]), ("3pwm5start", []), ("3pwm5start", ["pwm", "watchdog"])]:
            with self.assertRaises(ValueError):
                budget.check_ir(ir, flags)
        source = (cases.ROOT / "devices/firmware/mh1902t-bringup/src/optional.rs").read_text()
        chip = (cases.ROOT / "devices/chips/megahunt/mh1902t/src/lib.rs").read_text()
        budget.reference_routes(source, chip)
        for wrong in ("reserve_uart2_pc13", "reserve"):
            with self.assertRaises(ValueError):
                budget.reference_routes(source.replace("reserve_uart2_pc10", wrong), chip)
        for before, after in (("Pc10, 0", "Pc13, 0"), ("Pc10, 0", "Pc10, 3"), ("Pc15, 3", "Pc15, 0")):
            with self.assertRaises(ValueError):
                budget.reference_routes(source, chip.replace(before, after))
        with self.assertRaises(ValueError):
            budget.reference_routes(source.replace("Route::Uart1,", ""), chip)
        with self.assertRaises(ValueError):
            budget.reference_routes(source, chip.replace("Pad::Pd4, Pad::Pd5", "Pad::Pd5, Pad::Pd4"))
        with self.assertRaises(ValueError):
            budget.reference_routes(source.replace("Pwm4Pa4", "Pwm4Pb4"), chip)

    def test_long_ota_case_still_requires_its_own_result(self):
        progress = "test boot has been running for over 60 seconds\n"
        passed = "test boot ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        cases.verify("boot", progress + passed)
        for wrong in (progress, progress.replace("boot", "other") + passed, progress + passed + passed):
            with self.assertRaises(ValueError):
                cases.verify("boot", wrong)

    def test_manifest_requires_digest_fixture(self):
        import os
        import tempfile
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, FR29_AB_TEST_IMAGES=tmp), \
                patch.object(cases, "run_case") as run, patch("scripts.assurance.receipt") as emit:
            for runtime in ("bare", "freertos"):
                for slot in ("a", "b"):
                    path = Path(tmp) / f"{runtime}-{slot}.bin"
                    path.write_bytes(b"image")
            path.unlink()
            with self.assertRaises(ValueError):
                cases.run_ota("manifest")
            run.assert_not_called()
            emit.assert_not_called()
            path.write_bytes(b"image")
            cases.run_ota("manifest")
            run.assert_called_once()
            emit.assert_called_once_with("ota_manifest")

    def test_ota_group_receipts_require_actual_exact_results(self):
        from scripts import assurance
        from subprocess import CompletedProcess
        import os

        def success(name):
            return CompletedProcess([], 0, f"test {name} ... ok\n"
                "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n")

        def simulate(command, **kwargs):
            self.assertNotIn("GITHUB_OUTPUT", kwargs["env"])
            return success(command[-4])

        for group, names in cases.OTA.items():
            step = {"dp": "psram", "manifest": "digest"}.get(group, group)
            with self.subTest(group=group), patch.object(assurance, "receipt") as emit, \
                    patch.dict(os.environ, GITHUB_OUTPUT="unused"), patch("builtins.print"), \
                    patch.object(cases, "check_manifest_fixture"), \
                    patch.object(cases.subprocess, "run", side_effect=simulate) as run:
                cases.run_ota(group)
                self.assertEqual([call.args[0][-4] for call in run.call_args_list], list(names))
                emit.assert_called_once_with("ota_" + group)
                self.assertIn("ota_" + group, assurance.JOBS["device-regression"][step][1])
                emit.reset_mock()
                last = success(names[-1]).stdout
                for bad in ("", "test result: ok. 0 passed", success("other").stdout,
                            last + "test extra ... ok\n", last + "test extra ... ignored\n",
                            last.replace("0 ignored", "1 ignored")):
                    run.side_effect = [success(n) for n in names[:-1]] + [CompletedProcess([], 0, bad)]
                    with self.assertRaises(ValueError):
                        cases.run_ota(group)
                    emit.assert_not_called()
                run.side_effect = [CompletedProcess([], 1, success(names[0]).stdout)]
                with self.assertRaises(SystemExit):
                    cases.run_ota(group)
                emit.assert_not_called()
                run.side_effect = simulate
                for bad in ((), names + names, ("other",)):
                    with patch.dict(cases.OTA, {group: bad}), self.assertRaises(ValueError):
                        cases.run_ota(group)
                    emit.assert_not_called()

    def test_ota_workflow_requires_group_and_budget_together(self):
        from scripts import assurance
        text = (cases.ROOT / ".github/workflows/check.yml").read_text()
        for group in cases.OTA:
            line, = [line for line in text.splitlines() if line.endswith("--ota " + group)]
            for replacement in ("", line+"\n"+line, "          if false; then\n"+line+"\n          fi"):
                with self.subTest(group=group, replacement=replacement), self.assertRaises(ValueError):
                    assurance.workflow(text.replace(line, replacement))

    def test_ci_uses_each_reviewed_group_once(self):
        text = (cases.ROOT / ".github/workflows/check.yml").read_text()
        steps = [line.strip() for line in text.splitlines()]
        for group, var in (("signed", "lab"), ("digest", "images"), ("manifest", "images"), ("dp", "dp_images")):
            prefix = "FR29DP" if group == "dp" else "FR29"
            cmd = f'{prefix}_AB_TEST_IMAGES="${var}" python3 -B ../../../scripts/guide_cases.py --ota {group}'
            self.assertEqual(steps.count(cmd), 1)
            if group != "manifest":
                budget_var = "budget" if group == "signed" else var
                cmd = (f'"$RUNNER_TEMP/fr80-model/bin/python" -B ../../../scripts/profile_budget.py {group} '
                       f'"${budget_var}" >> "$GITHUB_STEP_SUMMARY"')
                self.assertEqual(steps.count(cmd), 1)
            with patch.object(cases, "run_case") as run:
                cases.ota(group)
                self.assertGreater(run.call_count, 0)
                self.assertEqual([call.args[0] for call in run.call_args_list], list(cases.OTA[group]))
                for call in run.call_args_list:
                    name, argv, cwd = call.args
                    self.assertEqual(argv[-4:], [name, "--", "--ignored", "--exact"])
                    test = (cwd / "tests" / (argv[argv.index("--test")+1] + ".rs")).read_text()
                    self.assertRegex(test, r'#\[ignore[^\n]+\nfn ' + name + r'\(')

    def test_unchanged_acceptance_cannot_cover_an_upgrade(self):
        from scripts.delivery import upgrade
        old = dict(revision="a"*40, bin="demo", lock_sha256="b"*64,
                   rules={key: dict(source="downstream.md", scope="all", mode="inherit", evidence="before")
                          for key in ("DS-01", "DS-02")})
        old["rules"]["DS-01"].update(mode="strengthen", constraint="limit")
        current = copy.deepcopy(old)
        current["revision"] = "c"*40
        with self.assertRaises(ValueError):
            upgrade(old, current)
        current["rules"]["DS-02"]["evidence"] = "after"
        upgrade(old, current)
        for bad in [dict(old, rules={}), dict(old, rules={"DS-01": old["rules"]["DS-01"]}),
                    dict(old, lock_sha256="0"), dict(old, revision="HEAD")]:
            with self.assertRaises(ValueError):
                upgrade(bad, current)
        for field in ("scope", "constraint"):
            changed = copy.deepcopy(current)
            changed["rules"]["DS-01"][field] = "relaxed"
            with self.assertRaises(ValueError):
                upgrade(old, changed)
        historical = copy.deepcopy(old)
        historical["rules"]["DS-02"].update(mode="exception", reviewed=old["revision"],
                                              reason="legacy", protection="guard", approval="decision-01",
                                              expires="2020-01-01", exit="sdk-2")
        upgrade(historical, current)
        current["rules"].clear()
        with self.assertRaises(ValueError):
            upgrade(old, current)
