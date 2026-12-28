"""Counterexamples for offline CI evidence, target identity and maintenance tools."""
import tempfile
import json
from pathlib import Path
import re
import subprocess
import sys
import os
import unittest
from unittest.mock import patch

from scripts import acceptance_report as ar, assurance, delivery, device_evidence as ev, profile_checks as pc


class RustCases(unittest.TestCase):
    def test_hits(self):
        from scripts import ci_cases as cc
        log = ("running 2 tests\ntest b ... ok\ntest a ... ok\n"
               "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n")
        empty = "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n"
        expected = cc.inventory(log)
        self.assertEqual(expected, cc.inventory(log.replace("test b ... ok\ntest a", "test a ... ok\ntest b")))
        with patch.dict(cc.CASES, {"probe": expected}):
            cc.verify("probe", log)
            for bad in ("", empty, log + empty, log + log, log.replace("test b", "test a"),
                        log.replace("test b", "test c"), log.replace("b ... ok", "b ... ignored"),
                        log.replace("test a ... ok", ""), log.replace("2 passed", "1 passed"),
                        log.replace("0 filtered", "1 filtered"), log.replace("running 2", "running 1"),
                        log.replace(" ... ok", " ... FAILED"), log+"running 0 tests\n"):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    cc.verify("probe", bad)

    def test_ignored(self):
        from scripts import ci_cases as cc
        text = ("running 2 tests\ntest a ... ok\ntest b ... ignored, requires ARM\n"
                "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;\n")
        with patch.dict(cc.CASES, {"probe": cc.inventory(text)}):
            cc.verify("probe", text)
            with self.assertRaises(ValueError):
                cc.verify("probe", text.replace("test b", "test c"))

    def test_unchecked_command_or_trigger_change(self):
        body = (assurance.ROOT/".github/workflows/check.yml").read_text()
        item = "ci_cases.py psram_1"
        for bad in (body.replace(item, item+"\n          cargo test --locked"),
                    body.replace(item, item+"\n      - run: cargo test"),
                    body.replace("push, pull_request", "pull_request"),
                    body.replace("miri,rust-src", "rust-src"), body.replace("'3.14'", "'3.13'")):
            with self.assertRaises(ValueError):
                assurance.workflow(bad)

    def test_dp_matrix_cannot_lose_or_repeat_a_build(self):
        source = (assurance.ROOT/".github/workflows/check.yml").read_text()
        assurance.workflow(source)
        # Mutate just the DP step. Its host test, budget and OTA commands still match.
        start = source.index("        id: psram\n")
        end = source.index("\n      - name:", start)
        step = source[start:end]
        changes = (
            ("psram-display psram-display,freertos", "psram-display"),
            ("pwm-backlight,spi-panel-probe pwm-backlight,spi-panel-probe,freertos",
             "pwm-backlight,spi-panel-probe"),
            ("psram,ble-scan freertos,psram,ble-scan", "psram,ble-scan psram,ble-scan"),
            ("psram,ble-central freertos,psram,ble-central", "psram,ble-central"),
            ("ble-gatt-client ble-gatt-peripheral ble-gatt-dual",
             "ble-gatt-client ble-gatt-peripheral ble-gatt-peripheral"),
            ('"$role,psram-display" "freertos,$role,psram-display"', '"$role,psram-display"'),
            ("for timing in '' ',ble-service-timing'", "for timing in ''"),
            ("for runtime in bare rtos", "for runtime in bare bare"),
            ("for sequence in 16 17", "for sequence in 17"),
            ("for slot in A B", "for slot in A A"),
            ("for runtime_feature in '' 'freertos,'", "for runtime_feature in ''"),
            ('for field in command result fault gated_us', 'for field in command result fault'),
        )
        for old, new in changes:
            self.assertIn(old, step)
            # Each occurrence (including the two slot loops) must be required independently.
            for match in re.finditer(re.escape(old), step):
                changed = step[:match.start()] + new + step[match.end():]
                with self.subTest(old=old, offset=match.start()), self.assertRaisesRegex(ValueError, "build matrix"):
                    assurance.workflow(source[:start]+changed+source[end:])

    def test_dp_loop_body_cannot_ignore_the_selected_profile(self):
        source = (assurance.ROOT/".github/workflows/check.yml").read_text()
        for old, new in (
            ('--features "ble-ota-unit-start,ble-service-timing,$runtime_feature$role"',
             '--features "ble-ab-ota,$runtime_feature$role"'),
            ('--features "freertos,psram,$role$timing"', '--features "freertos,psram,$role"'),
            ('--lib --features "$features"', '--lib --features spi-panel-probe'),
        ):
            self.assertIn(old, source)
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, "FR8029DP build or verification"):
                assurance.workflow(source.replace(old, new, 1))

    def test_workflow_requires_setups_and_cases(self):
        body = (assurance.ROOT/".github/workflows/check.yml").read_text()
        assurance.workflow(body)
        for marker in ("Prepare offline MH1902T emulator", "Prepare pinned Rust toolchain",
                       "Prepare FreeRTOS kernel checkout", "Prepare Cortex-M33 model tools",
                       "Prepare RISC-V compiler target", "ci_cases.py psram_1", "ci_cases.py scan_1"):
            self.assertIn(marker, body)
            with self.subTest(marker=marker), self.assertRaises(ValueError):
                assurance.workflow(body.replace(marker, "missing", 1))


class Attributes(unittest.TestCase):
    @staticmethod
    def sample(payload=b"\x06\x11\x07M\x08\x00\x09\x03"):
        record = b"\x01" + (len(payload)+5).to_bytes(4, "little") + payload
        return b"A" + (len(record)+10).to_bytes(4, "little") + b"aeabi\0" + record

    def test_explicit_isa_tags(self):
        arch, arm, thumb = b"\x06\x11\x07M", b"\x08\x00", b"\x09\x03"
        for chip in ("fr8026d", "fr8029d"):
            pc.arm_attributes(self.sample(arch+thumb+arm), chip, 0x05000200)
            for tags in (b"", arm, thumb, arm+arm+thumb, arm+thumb+thumb,
                         b"\x08\x01"+thumb, arm+b"\x09\x00", arm+b"\x09\x7f"):
                with self.subTest(chip=chip, tags=tags), self.assertRaises(ValueError):
                    pc.arm_attributes(self.sample(arch+tags), chip, 0x05000200)

    def test_wrong_or_ambiguous_architecture(self):
        pc.arm_attributes(self.sample(), "fr8026d", 0x05000200)
        for payload in (b"", b"\x06\x0a\x07M", b"\x06\x11\x07A", b"\x06\x11\x07M\x1c\x01",
                        b"\x06\x11\x07M\x06\x11", b"\x06\x11\x07M\x07M",
                        b"\x06\x11\x07M\x05abc", b"\x06\x11\x07M\x08"):
            with self.subTest(payload=payload), self.assertRaises(ValueError):
                pc.arm_attributes(self.sample(b"\x08\x00\x09\x03"+payload), "fr8029d", 0x05000200)
        for data in (b"", bytes(29), self.sample()[:-1], self.sample()*2):
            with self.assertRaises(ValueError):
                pc.arm_attributes(data, "fr8026d", 0x05000200)


class Preparation(unittest.TestCase):
    def test_folder_and_kernel_identity(self):
        from scripts import doctor
        with patch.dict(os.environ, {"FREERTOS_KERNEL_DIR": "missing-kernel"}):
            self.assertFalse(doctor.kernel(doctor.kernel_path()))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for f in ("tasks.c", "list.c", "include/FreeRTOS.h", "portable/GCC/ARM_CM33_NTZ/non_secure/port.c"):
                (root/f).parent.mkdir(parents=True, exist_ok=True)
                (root/f).touch()
            with patch.object(doctor, "output", side_effect=[tmp, doctor.KERNEL, ""]):
                self.assertTrue(doctor.kernel(root))
            with patch.object(doctor, "output", return_value=tmp):
                self.assertFalse(doctor.kernel(root/"include"))
            for results in (["other"], [doctor.KERNEL, "M tasks.c"], [doctor.KERNEL, None]):
                with patch.object(doctor, "output", side_effect=[tmp, *results]):
                    self.assertFalse(doctor.kernel(root))
            (root/"tasks.c").unlink()
            with patch.object(doctor, "output", return_value=tmp):
                self.assertFalse(doctor.kernel(root))

    def test_doctor_failure_prevents_partial_local_receipt(self):
        with patch("scripts.doctor.check", return_value=False), patch.object(ar, "fingerprint"), \
                patch.object(ar.subprocess, "run") as runner:
            self.assertFalse(ar.local())
            runner.assert_not_called()

    @patch("scripts.doctor.checks", return_value=[("normal", True)])
    @patch("scripts.doctor.extras", return_value=[("models", False)])
    def test_optional_prerequisites(self, extras, checks):
        from scripts import doctor
        with patch("builtins.print"):
            self.assertTrue(doctor.check())
            self.assertFalse(doctor.check(strict=True))
            checks.return_value = [("missing", False)]
            self.assertFalse(doctor.check())

    def test_interpreter_with_spaces(self):
        with tempfile.TemporaryDirectory(prefix="test interpreter ") as folder:
            command = Path(folder)/"python executable"
            command.symlink_to(sys.executable)
            result = subprocess.run(["make", "-n", "doctor", f"PYTHON={command}"],
                                    cwd=assurance.ROOT, capture_output=True, text=True, check=True)
            self.assertIn(f'"{command}" -B scripts/doctor.py', result.stdout)

    def test_device_tools_and_unknown_file(self):
        paths = ["devices/firmware/fr8029dp-bringup/tools/check_gatt_client_stack.py",
                 "devices/scripts/firmware_budget.py", "devices/scripts/ble_ota.swift",
                 "devices/firmware/fr8029d-bringup/build-radio.sh", ".gitleaks.toml",
                 "devices/platform.c", "devices/startup.S", "devices/link.x", "unknown.config"]
        groups = delivery.review_scope(paths, "a", "b")
        self.assertEqual(groups["tools"], sorted(paths[:5]))
        self.assertEqual(groups["platform_inputs"], sorted(paths[5:8]))
        self.assertEqual(groups["other"], paths[8:])

    def test_review_scope(self):
        files = ["crates/example/Cargo.toml", "docs/standards/README.md", "rust-toolchain.toml",
                 "devices/crates/demo/src/driver.rs", "devices/runtimes/freertos/header.h",
                 ".github/workflows/check.yml", "crates/example/tests/test.rs"]
        def manifest(revision, path):
            return '[features]\ndefault = ["' + revision + '"]'
        with patch.object(delivery, "manifest_at", side_effect=manifest):
            groups = delivery.review_scope(files, "old", "new")
        self.assertEqual(groups["standards"], files[1:2])
        self.assertEqual(groups["interface_candidates"], files[3:5])
        self.assertEqual(set(groups["tools"]), {files[2], files[5]})
        self.assertEqual(groups["defaults"][files[0]], {"before": ["old"], "after": ["new"]})


class Logs(unittest.TestCase):
    def test_evidence(self):
        from scripts import ci_details as cd
        miri = "Miri verified Rust callback and resource ownership"
        cd.analyze("miri", miri)
        for output in ("", miri+"\n"+miri, miri+"\n##[error]failed"):
            with self.assertRaises(ValueError):
                cd.analyze("miri", output)
        qemu = []
        for runtime in ("bare", "freertos"):
            qemu.append(f"PASS {runtime} 3, corrupted startup data rejected")
            for opts in ev.REPLAY:
                qemu.extend([f"sdk-replay{opts} {runtime} mh1902t-replay: ok",
                             f"PASS {runtime} reference handoff, IRQ9, three beats and bad init rejection"])
        faults = [f"{case.split('.')[-1]} ({case}) ... ok" for case in ev.FAULTS]
        text = "\n".join([*qemu, cd.FAULT_COMMAND, *faults, f"Ran {len(faults)} tests in 0s", "OK"])
        self.assertIn("17/17", cd.analyze("mh1902t", text))
        for bad in (text.replace(" ... ok", " ... skipped", 1), text.replace(" ... ok", " ... ERROR", 1),
                    text.replace(faults[0], faults[0][:-2]+"skipped\n"+faults[0]),
                    text.replace(faults[0], faults[1]), text.replace(qemu[0], ""), text.replace(qemu[1], "other")):
            with self.assertRaises(ValueError):
                cd.analyze("mh1902t", bad)

    def test_matched_attempt_only(self):
        from scripts import ci_details as cd
        revision = "b"*40
        stamp = "2026-01-01T01:00:00Z"
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            file = folder/"offline-regression.log"
            step = dict(name="callback", started_at=stamp, completed_at=stamp,
                        conclusion="success", status="completed")
            job = dict(name="offline-regression", head_sha=revision, run_id=20, run_attempt=1, head_branch="main",
                       steps=[step, step | dict(name="Require execution receipts")])
            command = "make callback-miri"
            lines = ["Complete job name: offline-regression", "##[group]Run "+command,
                     "##[endgroup]", cd.MIRI, "##[group]Run next",
                     "##[group]Run python3 -B scripts/assurance.py receipts offline-regression",
                     "##[endgroup]", cd.identity(revision, 20, 1, "offline-regression", "refs/heads/main")]
            text = "".join(stamp+" "+s+"\n" for s in lines)
            def run():
                return cd.details(folder, job, "callback", command)[0]
            self.assertFalse(run())
            file.write_text(text)
            self.assertTrue(run())
            for bad in (text+text, text.replace("attempt 1", "attempt 2"), text.replace("run 20", "run 21"),
                        text.replace(revision, "c"*40), text.replace("offline-regression", "device-regression"),
                        text.replace(stamp, "2026-01-01T01:00:02Z"), text.replace(cd.MIRI, ""),
                        text.replace("##[endgroup]", ""), text.replace("refs/heads/", "refs/tags/"),
                        text.replace("receipts offline-regression", "other"),
                        text.replace("receipts offline-regression\n"+stamp+" ##[endgroup]",
                                     "receipts offline-regression\n"+stamp+" ##[group]Run other\n"+stamp+" ##[endgroup]"),
                        text.replace(stamp+" MoteFrame", "1999-01-01T01:00:00Z MoteFrame"),
                        text.replace("MoteFrame evidence", "Post job cleanup.\n"+stamp+" MoteFrame evidence")):
                file.write_text(bad)
                self.assertFalse(run())
            file.write_text(text)
            step["conclusion"] = "skipped"
            self.assertFalse(run())

    def test_details_redact_untrusted_text(self):
        from scripts import ci_details as cd
        name = ev.FAULTS[0].split(".")[-1]
        line = f"{name} ({ev.FAULTS[0]}) ... skipped 'private path'"
        text = cd.incomplete("mh1902t", line)
        self.assertIn(name+" skipped", text)
        self.assertNotIn("private path", text)
        self.assertIn(name+" failed", cd.incomplete("mh1902t", line.replace("skipped", "FAIL")))

    def test_full_report_and_fault_skip(self):
        from scripts import ci_details as cd
        revision, source = "a"*40, "b"*64
        url = ar.ACTIONS+"21"
        run = dict(id=21, run_attempt=1, event="push", head_branch="main", head_sha=revision,
                   name="portable-check", path=".github/workflows/check.yml", html_url=url,
                   status="completed", conclusion="success")
        stamp = "2026-01-01T01:00:00Z"
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/"run.json").write_text(json.dumps(run))
            local = dict(base=revision, source=source, checks=dict.fromkeys(ar.LOCAL, "passed"))
            (folder/"local.json").write_text(json.dumps(local))
            for i, name in enumerate(ar.JOBS, 1):
                steps = [dict(name=s, status="completed", conclusion="success",
                              started_at=stamp, completed_at=stamp) for s in ar.step_names(name)]
                job = dict(run, id=i, name=name, run_id=21, workflow_name=run["name"],
                           steps=steps, html_url=f"{url}/job/{i}")
                (folder/(name+".json")).write_text(json.dumps(job))
                if name not in cd.SPECIAL:
                    continue
                lines = ["Complete job name: "+name]
                if cd.SPECIAL[name] == "swift":
                    for key, (command, _) in list(ar.JOBS[name].items())[1:]:
                        lines.extend(["##[group]Run "+command, "##[endgroup]"])
                        lines.extend(assurance.SWIFT_PASS.get(key, "").splitlines())
                else:
                    command = ar.JOBS[name][cd.SPECIAL[name]][0]
                    lines.extend(["##[group]Run "+command, "##[endgroup]"])
                if cd.SPECIAL[name] == "miri":
                    lines.append(cd.MIRI)
                elif cd.SPECIAL[name] == "mh1902t":
                    for runtime in ("bare", "freertos"):
                        lines.append(f"PASS {runtime} 3, corrupted startup data rejected")
                        for opts in ev.REPLAY:
                            lines.extend([f"sdk-replay{opts} {runtime} mh1902t-replay: synthetic",
                                          f"PASS {runtime} reference handoff, IRQ9, three beats and bad init rejection"])
                    lines.append(cd.FAULT_COMMAND)
                    lines.extend(f"{c.split('.')[-1]} ({c}) ... ok" for c in ev.FAULTS)
                    lines.extend([f"Ran {len(ev.FAULTS)} tests in 1s", "OK"])
                lines.extend(["##[group]Run python3 -B scripts/assurance.py receipts "+name, "##[endgroup]",
                              cd.identity(revision, 21, 1, name, "refs/heads/main"), "Post job cleanup."])
                (folder/(name+".log")).write_text("".join(stamp+" "+s+"\n" for s in lines))
            self.assertTrue(ar.report(folder, revision, source)[1])
            log = folder/"device-regression.log"
            log.write_text(log.read_text().replace(" ... ok", " ... skipped", 1))
            text, passed = ar.report(folder, revision, source)
            self.assertFalse(passed)
            self.assertIn("16/17", text)
            self.assertIn("test_hardfault_is_not_bad_data skipped", text)
            self.assertIn("incomplete or failed · completed/success", text)
