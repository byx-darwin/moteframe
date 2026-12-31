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

from scripts import acceptance_report as ar, assurance, ci_cases as cc, delivery, device_evidence as ev, profile_checks as pc


class RustCases(unittest.TestCase):
    def test_signed_budget_is_separate_from_random_replay(self):
        text = (assurance.ROOT/".github/workflows/check.yml").read_text()
        block = text.split("        id: signed\n", 1)[1].split("      - name:", 1)[0]
        for command in ('scripts/release_linux.py budget', '--replay-key "$lab/public.sec1"',
                        'cp "$budget"/replay/*.bin "$budget"/replay/*.manifest "$lab/"',
                        'openssl ecparam -name prime256v1 -genkey', 'openssl dgst -sha256 -sign "$lab/test.pem"',
                        'FR29_AB_TEST_IMAGES="$lab"', 'scripts/profile_budget.py signed "$budget"'):
            with self.subTest(command=command):
                self.assertEqual(block.count(command), 1)
                with self.assertRaises(ValueError):
                    assurance.workflow(text.replace(block, block.replace(command, "echo missing", 1), 1))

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
            cm3 = "portable/GCC/ARM_CM3/port.c"
            for f in ("tasks.c", "list.c", "include/FreeRTOS.h", "portable/GCC/ARM_CM33_NTZ/non_secure/port.c"):
                (root/f).parent.mkdir(parents=True, exist_ok=True)
                (root/f).touch()
            with patch.object(doctor, "output", side_effect=[tmp, doctor.KERNEL, ""]):
                self.assertFalse(doctor.kernel(root))
            (root/cm3).parent.mkdir(parents=True)
            (root/cm3).touch()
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


def receipt_lines(job):
    return ["env:", *(f"  {assurance.variable(key)}: {value}" for key, _, value in assurance.fields(job))]


def python_lines(job):
    from scripts import python_cases
    full = job == "offline-regression"
    name = "portable" if full else "python_tests"
    required = len(python_cases.inventory(full, ci=True)[0])
    invocation = ['"python3" -B -m scripts.python_cases full'] if full else []
    command = ar.JOBS[job][name][0]
    return ["##[group]Run "+command, command, "##[endgroup]", *invocation, "Ran 200 tests in 1.2s", "", "OK",
            f"Python cases: 200 passed, {required} required, 0 deferred []"]


def local_evidence():
    from scripts import doctor, python_cases
    return dict(tools=dict.fromkeys(("python", "rustc", "cargo", "clang"), "1.2.3"),
                deferred=list(doctor.OPTIONAL[2:]),
                python=dict(passed=100, required=len(python_cases.REQUIRED)+3, skipped=[], allowed=[]))


def budget_lines():
    from scripts import acceptance
    import hashlib
    tools = dict.fromkeys(("rustc", "cargo", "clang", "rust-lld"), "1.0.0")
    for group, keys in acceptance.MATRIX.items():
        for key in sorted(keys):
            chip, runtime, variant = key[:3]
            rtos = runtime == "freertos"
            d = chip == "fr8029d"
            extra = 8192*("dual" in variant)+16384*(group == "signed")
            msp = (1792 if rtos else 22272+extra) if d else (4096 if rtos else 38912) if group == "dp" else 2048
            stack = (17408 if group == "services" else 22528+extra) if d else 33792 if group == "dp" else 2048
            diag = 256 if d else 0
            capacity = 86016 if d else 65536 if chip == "mh1902t" else 47104 if group == "dp" else 12288
            if group == "services":
                from devices.scripts.firmware_budget import BASE
                static = BASE[chip][rtos][1] + sum({"resources": 8, "logging": 32, "diagnostics": 16}[f]
                                                     for f in variant)
            elif group == "mh":
                static = 2384 if rtos else 32
            else:
                static = 256 + (stack if not d and rtos else 0)
            free = capacity - msp - static - diag - (stack if rtos and d else 0)
            if d:
                # Independent fixture offsets (bare MSP, FreeRTOS task area).
                data_end = {"services": (4096, 1024), "signed": (5632, 4096),
                            "digest": (5632, 4096) if variant == "ota-dle" else (4096, 2560)}[group][rtos]
                start = data_end + (stack if rtos else 0)
            elif group == "dp":
                start = 40960 if rtos else 8192
            else:
                start = capacity - msp
            offsets = dict(static=0, msp=start)
            if d:
                offsets["reserved_diagnostics"] = start+msp
                if rtos:
                    offsets["task_stacks"] = start-stack
            tail = capacity-start-msp-diag
            sizes = (512, static, msp, stack if rtos else 0, diag,
                     dict(free=free, largest_gap=max(free-tail, tail), offsets=offsets))
            image = acceptance.budget_row(group, key, sizes, hashlib.sha256(repr(key).encode()).hexdigest())
            yield acceptance.BUDGET_PREFIX + json.dumps(dict(context=["a"*40, "21", "1"], tools=tools, image=image))


def fake_rust(names, ignored=()):
    yield f"running {len(names)+len(ignored)} tests"
    yield from (f"test {case} ... ok" for case in names)
    yield from (f"test {case} ... ignored" for case in ignored)
    yield f"test result: ok. {len(names)} passed; 0 failed; {len(ignored)} ignored; 0 measured; 0 filtered out;"


def device_suite(key):
    from scripts import ci_details, device_profiles
    yield "##[group]Run "+ar.JOBS["device-regression"][key][0]
    yield ar.JOBS["device-regression"][key][0]
    yield "##[endgroup]"
    if key in assurance.DEVICE_GROUPS:
        for command, check in zip(assurance.DEVICE_GROUPS[key][1], ev.CHECKS[key], strict=True):
            yield command
            if not check:
                continue
            if check[0] is ev.rust:
                yield from fake_rust(*check[1:])
            elif check[0] is ev.flash:
                yield from ev.FLASH
            elif check[0] is ev.task_probe:
                yield "freertos-task: load=4800 B static=2400 B MSP=2048 B task stacks=2048 B sha256="+"b"*64
                yield "PASS freertos-task rollover delay timeout IRQ6 rejected notified"
            elif check[0] is ev.uart_probe:
                for runtime, stacks in (("bare", 0), ("freertos", 2048)):
                    for index, profile in enumerate(("uart1", "uart2", "dual")):
                        digest = str((3 if stacks else 0)+index)*64
                        yield (f"uart-irq {runtime} {profile}: load=5700 B static={512+stacks} B MSP=2048 B "
                               f"task stacks={stacks} B sha256={digest}")
                        yield f"PASS uart-irq {runtime} {profile} rx tx masks fault isolated"
            elif check[0] is ev.qemu:
                for runtime in ("bare", "freertos"):
                    yield f"PASS {runtime} 3, corrupted startup data rejected"
                    for opts in ev.REPLAY:
                        yield replay_image(opts, runtime)
                        serial = ", IRQ6 RX/TX" if "uart1" in opts.split(",") else ""
                        serial += ", IRQ29 RX/TX" if "uart2" in opts.split(",") else ""
                        yield f"PASS {runtime} reference handoff, IRQ9{serial}, three beats and bad init rejection"
            else:
                yield from (f"{c.split('.')[-1]} ({c}) ... ok" for c in check[1])
                yield f"Ran {len(check[1])} tests in 1s"
                yield "OK"
    else:
        from scripts import profile_replay
        for command, case, records in profile_replay.contract(key, device_profiles, ci_details.PROFILE_TESTS):
            yield "+ "+command.format(lab="/tmp/mf-profile-demo", model="/tmp/fr80-model/bin/python",
                                      python="/usr/bin/python3")
            if case:
                for suite in device_profiles.CASE_NAMES[case]:
                    yield from fake_rust(suite)
            for line in records:
                yield line.format(digest=("c" if line.startswith(("boot ", "stig-")) else "b")*64)
        yield key+" verified "+" ".join(device_profiles.EXPECTED[key])


def device_commands(workflow, schema=4):
    from scripts import acceptance, ci_details, guide_cases, release_link as link
    direct = {}
    runs = {}
    for step in workflow.split("  device-regression:\n")[1].split("  mac-probe-regression:\n")[0].split("      - name: "):
        if "        run: |\n" in step:
            key = step.split("        id: ")[1].splitlines()[0]
            runs[key] = [line[10:] for line in step.split("        run: |\n")[1].rstrip().splitlines()]
    for line in workflow.splitlines():
        if "scripts/ci_cases.py " in line:
            case = line.split()[-1]
            direct.setdefault(case.rsplit("_", 1)[0], []).append((case, line.strip()))
    starts = {"signed": "umask 077", "summaries": 'model="$RUNNER_TEMP/fr80-model/bin/python"',
              "digest": "target=thumbv8m.main-none-eabi"}
    for key in ar.JOBS["device-regression"]:
        if key == "python_tests":
            yield from python_lines("device-regression")
        if key == "guides":
            yield "##[group]Run make guide-tests"
            yield from runs[key]
            yield "##[endgroup]"
            yield '"python3" -B scripts/check_skills.py'
            yield "Verified 18 embedded guides offline."
            yield '"python3" -B scripts/guide_cases.py'
            for tests in guide_cases.coverage().values():
                for test in tests:
                    yield test.rsplit("/", 1)[-1]+": 1 passed, 0 skipped"
            yield "18 guides, 44 offline cases"
        if key in assurance.DEVICE_GROUPS or key in assurance.device_profiles.EXPECTED:
            yield from device_suite(key)
        if key not in starts and key not in direct:
            continue
        yield "##[group]Run "+starts.get(key, "set -eo pipefail")
        for command in runs[key]:
            yield "\x1b[36;1m"+command+"\x1b[0m"
        yield "shell: /usr/bin/bash -e {0}"
        yield "env:"
        yield "  GITHUB_ACTIONS: true"
        if key == "signed":
            yield "  FR29_OTA_DEVICE_ID: 0123456789abcdef"
            yield "  FR29_RELEASE_CLASS: 46523830323944204556422074657374"
        yield "##[endgroup]"
        if schema >= 3 and key in ci_details.BUDGET_STEPS.values():
            tools = dict.fromkeys(("rustc", "cargo", "clang", "rust-lld"), "1.0.0")
            producer = dict(host="x86_64-unknown-linux-gnu", tools=tools)
            if schema == 4 and key == "signed":
                producer["signed_inputs"] = ci_details.budget_compare.signed_inputs()
                producer["tools"] = link.LOCK["tools"]
            yield ci_details.budget_compare.PREFIX+json.dumps(dict(context=["a"*40, "21", "1"], step=key,
                                                                 producer=producer))
        if key == "signed" and "scripts/release_linux.py budget" in workflow:
            images = [json.loads(line.removeprefix(acceptance.BUDGET_PREFIX))["image"] for line in budget_lines()]
            yield link.proof(["a"*40, "21", "1"], link.signed_rows(row for row in images if row["group"] == "signed"))
        for case, _ in direct.get(key, []):
            deferred = cc.CASES[case][2]
            body = [f"running {1+len(deferred)} tests", f"test fixture_{case} ... ok",
                    *(f"test {name} ... ignored" for name in deferred),
                    f"test result: ok. 1 passed; 0 failed; {len(deferred)} ignored; 0 measured; 0 filtered out;"]
            cc.CASES[case] = cc.inventory("\n".join(body))
            yield from body
            yield f"{case} verified 1 suites, 1 passed, {len(deferred)} deferred"
        for group in {"psram": ("dp",), "digest": ("digest", "manifest"), "signed": ("signed",)}.get(key, ()):
            for name in guide_cases.OTA[group]:
                yield f"{name}: 1 passed, 0 skipped"
        for line in budget_lines():
            row = json.loads(line.removeprefix(acceptance.BUDGET_PREFIX))["image"]
            if ci_details.BUDGET_STEPS[row["group"]] == key:
                yield line


def replay_image(opts, runtime):
    return (f"sdk-replay{opts} {runtime} mh1902t-replay: load=1234 B static=16 B "
            f"MSP=2048 B task stacks=0 B sha256={'a'*64}")


class Logs(unittest.TestCase):
    def check_legacy_budgets(self, folder, revision, source, stamp, checked, expected):
        from hashlib import sha256
        from scripts import budget_compare as bc, ci_details as cd
        # Use a short synthetic predecessor, independent of Git history and private logs.
        def body(commands):
            return "\n".join("          "+line for line in commands)
        previous = ["umask 077", bc.invocation("signed"), *assurance.commands("signed", "", legacy_signed=True)]
        legacy = checked.replace(body(cd.device_runs(checked)["signed"]), body(previous))
        block, = [b for b in legacy.split("\n      - ") if "\n        id: signed\n" in b]
        with self.assertRaises(ValueError):
            bc.verify_steps(legacy, allow_legacy=True)
        path = folder/"device-regression.log"
        original = path.read_text()
        receipts = original[original.index(stamp+" ##[group]Run python3 -B scripts/assurance.py receipts "):]
        for schema in (3, 2):
            workflow = legacy if schema == 3 else "\n".join(
                line for line in legacy.splitlines() if "scripts/budget_compare.py" not in line)
            lines = ["Complete job name: device-regression", *device_commands(workflow, schema)]
            path.write_text("".join(stamp+" "+s+"\n" for s in lines)+receipts)
            with (self.subTest(schema=schema), patch.object(cd, "workflow_at", return_value=workflow),
                  patch.object(bc, "LEGACY_SIGNED_STEP", sha256(block.rstrip().encode()).hexdigest())):
                export = {}
                text, ok = ar.report(folder, revision, source, budgets=export)
                self.assertTrue(ok, text)
                self.assertEqual(export["schema"], schema)
                self.assertEqual(export["groups"], expected["groups"])
                self.assertEqual("producers" in export, schema == 3)
                if schema == 3:
                    self.assertNotIn("signed_inputs", export["producers"]["signed"])
                self.assertFalse(bc.compare(export, expected)["comparable"])
        path.write_text(original)

    def check_ota_interleaving(self, folder, revision, source, stamp, expected):
        from scripts import guide_cases
        path = folder/"device-regression.log"
        original = path.read_text()
        first, second = [f"{stamp} {name}: 1 passed, 0 skipped\n" for name in guide_cases.OTA["digest"]]
        layout = f"{stamp} {guide_cases.LAYOUT}: 1 passed, 0 skipped\n"
        dp = f"{stamp} {guide_cases.OTA['dp'][0]}: 1 passed, 0 skipped\n"
        budgets = [line for line in original.splitlines(keepends=True) if '"group": "digest"' in line]
        self.assertEqual(len(budgets), 16)

        # Actions merged three stderr budgets before the second stdout result.
        def interleave(count):
            block = "".join(budgets[:count])
            return original.replace(first+second+layout+block, first+block+second+layout)

        mixed = interleave(3)
        # Preserve all seven Actions timestamp digits. Equal timestamps are valid.
        precise = mixed.replace(stamp, stamp[:-1]+".7174379Z")
        reversed_tick = precise.replace(second.replace(stamp, stamp[:-1]+".7174379Z"),
                                        second.replace(stamp, stamp[:-1]+".7174378Z"))
        signed = guide_cases.OTA["signed"][1]
        proof, = [line for line in mixed.splitlines(keepends=True) if "MoteFrame Linux signed v1 " in line]
        signed_line = f"{stamp} {signed}: 1 passed, 0 skipped\n"
        signed_failure = f"{stamp} test {signed} ... FAILED\n"
        repeat_failure = (f"{stamp} Traceback (most recent call last):\n"
                          f'{stamp}   File "scripts/profile_budget.py", line 159, in check_repeat\n'
                          f"{stamp} ValueError: missing, aliased or different signed repeat: bare-a-dual.elf\n")
        for valid in (mixed, interleave(len(budgets)), precise):
            self.assertNotEqual(valid, original)
            path.write_text(valid)
            export = {}
            text, ok = ar.report(folder, revision, source, budgets=export)
            self.assertTrue(ok, text)
            self.assertEqual(export, expected)
        invalid = {
            "missing": mixed.replace(second, ""),
            "duplicate": mixed.replace(second, second+second),
            "contradiction": mixed.replace(second, second+second.replace("1 passed", "0 passed")),
            "reversed": mixed.replace(second, "").replace(first, second+first),
            "after manifest": mixed.replace(second+layout, layout+second),
            "wrong step": mixed.replace(second, "").replace(dp, dp+second),
            "outside step": mixed.replace(second, second.replace(stamp, "2026-01-01T00:59:59Z")),
            "duplicate budget": mixed.replace(budgets[1], budgets[0]),
            "signed failure": mixed.replace(f"{stamp} {signed}:", signed_failure+f"{stamp} {signed}:"),
            "late proof": mixed.replace(proof, "").replace(signed_line, signed_line+proof, 1),
            "wrong Linux attempt": mixed.replace(proof, proof.replace(" 21 1 ", " 21 2 ")),
            "wrong Linux run": mixed.replace(proof, proof.replace(" 21 1 ", " 22 1 ")),
            "repeat conflict": mixed.replace(f"{stamp} {signed}:", repeat_failure+f"{stamp} {signed}:"),
            "signed compile error": mixed.replace(f"{stamp} {signed}:", f"{stamp} error: could not compile project\n{stamp} {signed}:"),
            "100 ns reversal": reversed_tick,
        }
        for case, broken in invalid.items():
            with self.subTest(case=case):
                self.assertNotIn(broken, (mixed, precise))
                path.write_text(broken)
                export = {}
                text, ok = ar.report(folder, revision, source, budgets=export)
                self.assertFalse(ok)
                budget_cases = {"duplicate budget", "late proof", "wrong Linux attempt", "wrong Linux run"}
                stage = "device ELF budgets" if case in budget_cases else "device Rust/OTA"
                self.assertIn(stage+" · unverified", text)
                self.assertEqual(export, {})
        path.write_text(original)

    def test_digest_must_describe_one_image(self):
        from scripts import acceptance as ac
        from copy import deepcopy
        rows = [json.loads(line[len(ac.BUDGET_PREFIX):])["image"] for line in budget_lines()]
        families = {group: [r for r in rows if r["group"] == group] for group in ac.MATRIX}
        services = families["services"]
        for index, row in enumerate(services):
            if len(row["profile"]) != 2:
                continue
            triple = next(s for s in services if len(s["profile"]) == 3 and s["chip"] == row["chip"]
                          and s["runtime"] == row["runtime"])
            bad = services.copy()
            bad[index] = dict(triple, profile=row["profile"])
            with self.assertRaisesRegex(ValueError, "digest"):
                ac.check_rows("services", bad)
        services[1]["elf_sha256"] = services[0]["elf_sha256"]
        with self.assertRaises(ValueError):
            ac.check_rows("services", services)
        # Different feature labels can legitimately link the same image.
        a, b = [r for r in families["digest"] if r["runtime"] == "bare" and
                r["profile"] in ("ota", "peripheral") and r["slot"] == "a"]
        b["elf_sha256"] = a["elf_sha256"]
        ac.check_rows("digest", families["digest"])
        bad = deepcopy(families["digest"])
        bad[families["digest"].index(b)]["bytes"]["load"] += 1
        with self.assertRaises(ValueError):
            ac.check_rows("digest", bad)

    def test_archive_recomputes_free_intervals(self):
        from scripts import acceptance as ac
        from copy import deepcopy
        rows = [json.loads(line[len(ac.BUDGET_PREFIX):])["image"] for line in budget_lines()]
        group = [row for row in rows if row["group"] == "digest"]
        ac.check_rows("digest", group)
        for gap in (1, group[0]["bytes"]["free"]):
            bad = deepcopy(group)
            bad[0]["bytes"]["largest_gap"] = gap
            with self.assertRaises(ValueError):
                ac.check_rows("digest", bad)
        for name, start in (("static", True), ("static", -1), ("msp", 1),
                            ("reserved_diagnostics", 86016), ("task_stacks", 0)):
            bad = deepcopy(group)
            next(r for r in bad if r["runtime"] == "freertos")["ram_offsets"][name] = start
            with self.assertRaises(ValueError):
                ac.check_rows("digest", bad)
        bad = deepcopy(group)
        del bad[0]["ram_offsets"]
        with self.assertRaises(ValueError):
            ac.check_rows("digest", bad)

    def test_profile_contract_against_archived_commands(self):
        # Independent fingerprints of normalized commands and output labels,
        # observed on the last V2 run. No runner paths or image hashes.
        import hashlib
        from scripts import profile_replay as replay, device_profiles as profiles
        expected = {
            "central": "9e7ebe2711b7bbdb4a113447b006834d44285c5f811c9091e5e0469613ec7f95",
            "fr26": "c28598602e2cb42fc4dac4c8f395d427cf99a73b9ed063345a7dc94237c83802",
            "mic1": "7d8e5752f1c1863ac67d1ff08e718f22bda4462c9680067d1acd016d2ad8203c",
            "secure_gatt": "663e27a4afd1cfeb7a18aff03dcf8aead386d6011a5b51725a20166c9c3e231d",
            "touch": "eb42f5547a855f094bb0dea6dd41d112c3c8e0b4c3d646908c6b54ad755e66a9",
            "m4": "ede8d39421d1b98f0955f05a463ecbdccb6f674d0ca58272673a6c333c4ea73a",
        }
        self.assertEqual(expected.keys(), profiles.EXPECTED.keys())
        for key, digest in expected.items():
            paths = {}
            rows = replay.records(list(device_suite(key))[2:-1], profiles)
            normalized = "\n".join(replay.normalize(line, paths) for line in rows)
            self.assertEqual(hashlib.sha256(normalized.encode()).hexdigest(), digest)

    def test_shifted_linker_anchors_with_consistent_free_intervals(self):
        from scripts import acceptance as ac
        from devices.scripts.firmware_budget import WINDOWS, region
        for line in budget_lines():
            row = json.loads(line[len(ac.BUDGET_PREFIX):])["image"]
            group, chip, sizes = row["group"], row["chip"], row["bytes"]
            key = chip, row["runtime"], row["profile"]
            low, high = WINDOWS[chip][:2] if group != "dp" else (0x20002000, 0x2000d800)
            for name in ("static", "msp"):
                offsets = row["ram_offsets"].copy()
                shift = 2048 if group == "dp" and key[1] == "freertos" else -8
                if name == "static":
                    offsets[name] += 4
                else:
                    for field in offsets.keys()-{"static"}:
                        offsets[field] += shift
                intervals = [(low+start, sizes[k]) for k, start in offsets.items()]
                moved = sizes | region(low, high, intervals)
                self.assertEqual(moved["free"], sizes["free"])
                with self.subTest(key=key, name=name), self.assertRaisesRegex(ValueError, "anchor"):
                    ac.check_layout(group, key, moved, offsets)

    def test_build_context_probe(self):
        from scripts import budget_compare as bc
        import io
        from contextlib import redirect_stdout
        checked = (assurance.ROOT/".github/workflows/check.yml").read_text()
        for step in bc.BUILD_STEPS:
            invocation = bc.invocation(step)
            for extra in ("export RUSTUP_TOOLCHAIN=stable", invocation):
                with self.assertRaises(ValueError):
                    assurance.workflow(checked.replace(invocation, invocation+"\n          "+extra))
        with self.assertRaises(ValueError):
            assurance.workflow(checked.replace("id: summaries", "id: summaries\n        working-directory: devices"))
        cwd = assurance.ROOT/"devices/firmware/fr8029d-bringup"
        rust = "rustc 1.100.1\nhost: x86_64-unknown-linux-gnu"
        env = dict(GITHUB_SHA="a"*40, GITHUB_RUN_ID="1", GITHUB_RUN_ATTEMPT="2",
                   FR29_OTA_DEVICE_ID="0123456789abcdef", FR29_RELEASE_CLASS=b"FR8029D EVB test".hex())
        from scripts import release_linux
        env["RUNNER_TEMP"] = "/tmp/demo"
        with (patch.dict(os.environ, env), patch.object(Path, "cwd", return_value=cwd),
              patch.object(release_linux, "probe", return_value=release_linux.LOCK["tools"]) as probe,
              redirect_stdout(io.StringIO()) as out):
            bc.capture("signed")
            probe.assert_called_once_with(Path("/tmp/demo/fr29-linux"))
            record = json.loads(out.getvalue().removeprefix(bc.PREFIX))
            self.assertEqual(record["producer"].get("signed_inputs"), {
                "public_sha256": "d0ea3e8f348efd269a3ecc0f6637f443148c0448088ed19aea3c2980f59ba3b0",
                "device_id": "0123456789abcdef", "release_class": b"FR8029D EVB test".hex(), "sequence": 2,
            })
            self.assertEqual(record["producer"]["tools"], release_linux.LOCK["tools"])
            self.assertNotIn("/tmp", out.getvalue())
            with self.assertRaises(ValueError):
                bc.capture("psram")
        with (patch.dict(os.environ, env), patch.object(Path, "cwd", return_value=cwd),
              patch.object(subprocess, "check_output", side_effect=[rust, rust, "/tmp/demo", "1.100.1", "20.1.0", "22.1.0"]) as query,
              redirect_stdout(io.StringIO())):
            bc.capture("digest")
            self.assertEqual(len(query.call_args_list), 6)
            self.assertTrue(all(call.kwargs["cwd"] == cwd for call in query.call_args_list))
        for field in ("FR29_OTA_DEVICE_ID", "FR29_RELEASE_CLASS"):
            with (patch.dict(os.environ, dict(env, **{field: "00"})), patch.object(Path, "cwd", return_value=cwd),
                  patch.object(release_linux, "probe", side_effect=AssertionError("invalid request reached Docker")),
                  self.assertRaisesRegex(ValueError, "signed budget environment")):
                bc.capture("signed")

    def test_budget_comparison(self):
        from scripts import acceptance as ac, budget_compare as bc
        from copy import deepcopy
        groups = {name: [] for name in ac.MATRIX}
        for line in budget_lines():
            row = json.loads(line[len(ac.BUDGET_PREFIX):])["image"]
            groups[row["group"]].append(row)
        tools = dict.fromkeys(("rustc", "cargo", "rust-lld", "clang"), "1.0.0")
        a = dict(schema=3, run=21, attempt=1, revision="a"*40, groups=groups, tool_differences={},
                 tools={k: tools.copy() for k in groups},
                 producers={k: dict(host="aarch64-apple-darwin", tools=tools.copy()) for k in groups})
        b = deepcopy(a)
        b["groups"]["dp"].reverse()
        # V3 did not identify the key used for signed builds.
        self.assertFalse(bc.compare(a, b)["comparable"])
        for archive in (a, b):
            archive["schema"] = 4
            archive["producers"]["signed"]["signed_inputs"] = bc.signed_inputs()
        self.assertTrue(bc.compare(a, b)["comparable"])
        for field, value in (("public_sha256", "0"*64), ("device_id", "0"*16),
                             ("sequence", 3), ("release_class", "0"*32)):
            changed = deepcopy(b)
            changed["producers"]["signed"]["signed_inputs"][field] = value
            with self.assertRaisesRegex(ValueError, "attempt"):
                bc.compare(a, changed)
            changed["attempt"] += 1
            self.assertEqual(bc.compare(a, changed)["reasons"], ["different signed inputs"])
        for field, value in (("public_sha256", "bad"), ("device_id", "0"), ("sequence", True),
                             ("sequence", 0), ("release_class", "test"), ("extra", "unknown")):
            bad = deepcopy(b)
            bad["producers"]["signed"]["signed_inputs"][field] = value
            with self.assertRaisesRegex(ValueError, "signed budget inputs"):
                bc.compare(a, bad)
        self.assertFalse(bc.compare(groups, a)["comparable"])
        old = dict(a, schema=2)
        del old["producers"]
        self.assertFalse(bc.compare(a, old)["comparable"])
        # Each attempt has one immutable result per configuration, regardless
        # of row order. A retry may produce a new image on the same revision.
        for archive in (old, a):
            conflict = deepcopy(archive)
            conflict["groups"]["dp"][0]["elf_sha256"] = "e"*64
            with self.assertRaisesRegex(ValueError, "attempt"):
                bc.compare(archive, conflict)
            conflict["attempt"] += 1
            self.assertEqual(bc.compare(archive, conflict)["changed"], 1)
        with self.assertRaisesRegex(ValueError, "revision"):
            bc.compare(a, dict(b, revision="f"*40))
        b["run"] += 1
        row = b["groups"]["dp"][0]
        row["bytes"]["load"] += 1
        with self.assertRaises(ValueError):
            bc.compare(a, b)
        row["elf_sha256"] = "d"*64
        result = bc.compare(a, b)
        self.assertEqual(result["count"], 110)
        self.assertEqual(result["changed"], 1)
        self.assertEqual(result["deltas"][0]["bytes"]["load"], 1)
        for field, value in (("host", "x86_64-unknown-linux-gnu"), ("tools", dict(tools, cargo="1.2.1"))):
            other = deepcopy(b)
            for g in ("mh", "services"):
                other["producers"][g][field] = value
            self.assertFalse(bc.compare(a, other)["comparable"])
        other = deepcopy(b)
        other["tools"]["dp"]["clang"] = "1.0.1"
        with self.assertRaises(ValueError):
            bc.compare(a, other)
        other["tool_differences"] = {"clang": {"1.0.0": ["digest", "mh", "services", "signed"], "1.0.1": ["dp"]}}
        self.assertFalse(bc.compare(a, other)["comparable"])
        for key in ("tools", "producers", "groups"):
            bad = deepcopy(b)
            del bad[key]["dp"]
            with self.assertRaises(ValueError):
                bc.compare(a, bad)

    def test_archive_rechecks_producer_limits(self):
        from scripts import acceptance as ac
        from copy import deepcopy
        grouped = {k: [] for k in ac.MATRIX}
        for line in budget_lines():
            row = json.loads(line[len(ac.BUDGET_PREFIX):])["image"]
            grouped[row["group"]].append(row)
        for group, rows in grouped.items():
            ac.check_rows(group, list(reversed(rows)))
            for image in rows:
                for metric in ("load", "static"):
                    data = deepcopy(rows)
                    item = data[rows.index(image)]
                    sizes = item["bytes"]
                    if metric == "load":
                        sizes[metric] = {"mh": 9216, "services": 3000}.get(group, 216*1024)
                        if group == "services" and item["profile"] == []:
                            from devices.scripts.firmware_budget import BASE
                            sizes[metric] = BASE[item["chip"]][item["runtime"] == "freertos"][0]+512
                    else:
                        sizes["static"] += 4096
                        sizes["free"] -= 4096
                        sizes["largest_gap"] -= 4096
                    message = r"load: .* exceeds" if metric == "load" else r"static RAM: .* exceeds"
                    with self.subTest(group=group, profile=item["profile"], metric=metric), self.assertRaisesRegex(ValueError, message):
                        ac.check_rows(group, data)
        data = grouped["digest"]
        a = next(r for r in data if (r["runtime"],r["profile"],r["slot"]) == ("bare","ota","a"))
        a["bytes"]["load"] = 82864
        ac.check_rows("digest", data)
        with self.assertRaises(ValueError):
            bad = deepcopy(data)
            bad[0]["bytes"]["largest_gap"] = 0
            ac.check_rows("digest", bad)
        a["bytes"]["load"] = 82865
        with self.assertRaises(ValueError):
            ac.check_rows("digest", data)
        service = grouped["services"]
        row = next(r for r in service if r["profile"] == ["resources"])
        row["bytes"]["static"] -= 1
        row["bytes"]["free"] += 1
        row["bytes"]["largest_gap"] += 1
        with self.assertRaisesRegex(ValueError, "missing service"):
            ac.check_rows("services", service)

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
                serial = ", IRQ6 RX/TX" if "uart1" in opts.split(",") else ""
                serial += ", IRQ29 RX/TX" if "uart2" in opts.split(",") else ""
                qemu.extend([replay_image(opts, runtime),
                             f"PASS {runtime} reference handoff, IRQ9{serial}, three beats and bad init rejection"])
        faults = [f"{case.split('.')[-1]} ({case}) ... ok" for case in ev.FAULTS]
        text = "\n".join([cd.MODEL_COMMAND, *qemu, cd.FAULT_COMMAND, *faults, f"Ran {len(faults)} tests in 0s", "OK"])
        self.assertIn("40/40", cd.analyze("mh1902t", text))
        self.assertIn("17/17 SDK replays", cd.analyze("mh1902t", text))
        for bad in (text.replace(" ... ok", " ... skipped", 1), text.replace(" ... ok", " ... ERROR", 1),
                    text.replace(faults[0], faults[0][:-2]+"skipped\n"+faults[0]),
                    text.replace(", IRQ6 RX/TX", "", 1), text.replace("test_uart1_faults", "test_uart1_vector"),
                    text.replace("test_uart1_rx_hex", "test_uart1_overlay"),
                    text.replace("test_uart2_faults", "test_uart2_vector"),
                    text.replace("test_uart2_dual", "test_uart2_feature"),
                    text.replace("test_kernel_port", "test_kernel_version"),
                    text.replace("test_static_task_contract", "test_task_stack"),
                    text.replace("test_uart_irq_ownership", "test_uart_irq_vectors"),
                    text.replace("test_uart_irq_vectors", "test_uart2_vector"),
                    text.replace("test_kernel_environment", "test_kernel_bare"),
                    text.replace("test_kernel_redirect", "test_kernel_owner"),
                    text.replace("test_shadow_bridge", "test_shadow_headers"),
                    text.replace(", IRQ29 RX/TX", ", IRQ6 RX/TX", 1),
                    text.replace("sdk-replay,uart1,uart2 ", "sdk-replay,uart2 ", 1),
                    text.replace(faults[0], faults[1]), text.replace(qemu[0], ""), text.replace(qemu[1], "other")):
            with self.assertRaises(ValueError):
                cd.analyze("mh1902t", bad)

    def test_contradictory_special_results(self):
        from scripts import ci_details as cd
        for marker in ("error: Miri execution failed", "error[E0080]: bad execution", "FAILED", "FAIL: run"):
            for lines in ((marker, cd.MIRI), (cd.MIRI, marker)):
                with self.subTest(lines=lines), self.assertRaises(ValueError):
                    cd.analyze("miri", "\n".join(lines))
        cd.analyze("miri", cd.MIRI)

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
                     *receipt_lines(job["name"]), "##[endgroup]", cd.identity(revision, 20, 1, "offline-regression", "refs/heads/main")]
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
                        text.replace("receipts offline-regression\n"+stamp+" env:",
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

    def test_prior_attempt_metadata(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            run = dict(id=21, run_attempt=3, event="push", head_branch="main", head_sha="a"*40,
                       name="portable-check", path=".github/workflows/check.yml", html_url=ar.ACTIONS+"21",
                       status="completed", conclusion="success")
            previous = dict(run, run_attempt=1, conclusion="failure")
            old = folder/"previous"
            old.mkdir()
            (folder/"run.json").write_text(json.dumps(run))
            (old/"run.json").write_text(json.dumps(previous))
            text, passed = ar.report(folder, run["head_sha"], "b"*64, history=[old])
            self.assertFalse(passed)
            self.assertIn("1 missing", text)
            self.assertIn("completed/failure", text)
            with self.assertRaises(ValueError):
                ar.attempt_history(run, [old, old])
            for key, value in (("id", 22), ("run_attempt", 3), ("run_attempt", True),
                               ("head_sha", "f"*40), ("path", "wrong"), ("event", "pull_request"),
                               ("head_branch", "dev"), ("status", "queued"), ("conclusion", "arbitrary")):
                (old/"run.json").write_text(json.dumps(previous | {key: value}))
                with self.assertRaises(ValueError, msg=key):
                    ar.attempt_history(run, [old])

    def check_device_suites(self, folder, revision, source, stamp):
        path = folder/"device-regression.log"
        original = path.read_text()
        pool = "test parallel_central_trials_keep_the_full_packet_pool_for_each_peer ... ok"
        dle = "test parallel_links_cannot_reset_another_radios_dle_observations ... ok"
        long_cmd = "--test board_radio -- --test-threads=8"
        for label in (pool, dle):
            self.assertGreaterEqual(original.count(label), 2)
            for index in (original.index(label), original.rindex(label)):
                for mutation in ("", label[:-2]+"FAILED", label[:-2]+"ignored", label+"\n"+stamp+" "+label):
                    path.write_text(original[:index]+mutation+original[index+len(label):])
                    export = {}
                    text, passed = ar.report(folder, revision, source, budgets=export)
                    self.assertFalse(passed)
                    self.assertIn("device suites", text)
                    self.assertFalse(export)
        for extra in ("bounded_and_filtered: 0 passed, 1 skipped", "bounded_and_filtered: 1 passed, 0 skipped",
                      "rejected: requires a Flash image", "Cortex-M33 model: full failed",
                      "12 SRAM STIG replays failed", "secure_gatt bare-short "+"c"*64, "+ cargo clippy --offline"):
            start = original.index(stamp+" ##[group]Run umask 077")
            path.write_text(original[:start]+stamp+" "+extra+"\n"+original[start:])
            export = {}
            self.assertFalse(ar.report(folder, revision, source, budgets=export)[1], extra)
            self.assertFalse(export)
        # A matching script does not cancel an environment override.
        start = original.index(stamp+" ##[group]Run umask 077")
        insert = original.index(stamp+"   GITHUB_ACTIONS: true", start)
        for name, value in (("FR29_OTA_DEVICE_ID", "0123456789abcdef"),
                            ("FR29_RELEASE_CLASS", "46523830323944204556422074657374")):
            with self.subTest(name=name):
                field = f"{stamp}   {name}: "
                self.assertIn(field+value, original)
                path.write_text(original.replace(field+value, field+"0"*len(value)))
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1])
                self.assertEqual(export, {})
        for override in ("RUSTFLAGS: -C opt-level=1", "RUSTUP_TOOLCHAIN: nightly",
                         "CARGO_ENCODED_RUSTFLAGS: -Cpanic=abort",
                         "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABI_LINKER: other",
                         "GITHUB_ACTIONS: false", "GITHUB_ACTIONS: true"):
            path.write_text(original[:insert]+stamp+"   "+override+"\n"+original[insert:])
            export = {}
            self.assertFalse(ar.report(folder, revision, source, budgets=export)[1], override)
            self.assertFalse(export)
        for cmd in ("make guide-tests", "python3 -B scripts/assurance.py profile central",
                    '"python3" -B scripts/check_skills.py', "sh build-radio.sh",
                    'cargo build --locked --release --target "$target"', "make external-product", "cargo test --locked --offline --all-features"):
            line = next(row for row in original.splitlines(keepends=True) if cmd in row and "##[group]" not in row)
            for bad in ("", line.replace(cmd, "echo ignored"), line+stamp+" export RUSTFLAGS=wrong\n"):
                path.write_text(original.replace(line, bad, 1))
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1], cmd)
                self.assertFalse(export)
        first = original.index(stamp+" ##[group]Run python3 -B -m scripts.python_cases reviewed")
        second = original.index(stamp+" ##[group]Run make guide-tests")
        end = original.index(stamp+" ##[group]Run python3 -B scripts/assurance.py receipts")
        path.write_text(original[:first]+original[second:end]+original[first:second]+original[end:])
        self.assertFalse(ar.report(folder, revision, source)[1])
        first_count = len(ev.CHECKS["roles"][0][1])
        for pattern, replacement in (
            ("MoteFrame Linux signed v1 ", "missing lock proof "),
            ("MoteFrame Linux signed v1 ", "error: signed repeat mismatch: bare-a-dual\n"+stamp+" MoteFrame Linux signed v1 "),
            ("MoteFrame Linux signed v1 ", "\x1b[31mMoteFrame Linux signed v1 bad\n"+stamp+" MoteFrame Linux signed v1 "),
            ("MoteFrame Linux signed v1 ", "MoteFrame Linux signed v1 invalid"+chr(10)+stamp+" MoteFrame Linux signed v1 "),
            ("MoteFrame Linux signed v1 ", "MoteFrame Linux signed v1 stale"),
            ('"step": "signed"', '"step": "digest"'),
            ('"signed_inputs":', '"missing_inputs":'),
            ("d0ea3e8f348efd269a3ecc0f6637f443148c0448088ed19aea3c2980f59ba3b0", "0"*64),
            ("MoteFrame producer v1 ", "missing producer "),
            ("MoteFrame producer v1 ", "MoteFrame producer v1 []"+chr(10)+stamp+" "),
            ("python3 -B ../../../scripts/budget_compare.py capture signed",
             "cargo build"+chr(10)+stamp+" python3 -B ../../../scripts/budget_compare.py capture signed"),
            ("budget_compare.py capture signed", "budget_compare.py capture digest"),
            ("18 guides, 44 offline cases", "18 guides, 43 offline cases"),
            ("bounded_and_filtered: 1 passed, 0 skipped", ""),
            ("bounded_and_filtered: 1 passed, 0 skipped", "bounded_and_filtered: 0 passed, 1 skipped"),
            ("bounded_and_filtered: 1 passed, 0 skipped", "permission_conflict_and_uncertain_release: 1 passed, 0 skipped"),
            ("rejected: requires a Flash image", "accepted: requires a Flash image"),
            ("rejected: requires FreeRTOS Flash with short BLE packets", ""),
            ("Cortex-M33 model: heartbeat passed", "Cortex-M33 model: heartbeat failed"),
            ("12 SRAM STIG replays passed", "12 SRAM STIG replays failed"),
            ("wearable-secure-probe,ble-gatt-dle --message-format", "wearable-secure-probe --message-format"),
            ("/tmp/mf-profile-demo/b.bin", "/tmp/mf-profile-other/b.bin"),
            (long_cmd, "--test board_radio"),
            (dle, dle+"\n"+stamp+" "+dle[:-2]+"ignored"),
            (f"running {first_count} tests", f"running {first_count+1} tests"),
            (assurance.DEVICE_GROUPS["roles"][1][0], pool+"\n"+stamp+" "+assurance.DEVICE_GROUPS["roles"][1][0]),
            ("central verified", "central skipped"),
            ("fr26 verified heartbeat-tests", "fr26 verified chip-link"),
            ("secure_gatt verified", "secure_gatt verified bare-short"),
            ("secure_gatt bare-long ", "secure_gatt bare-short "),
            ("boot "+"c"*64, "boot invalid"),
            ("stig-freertos-long "+"c"*64, "stig-bare-long "+"c"*64),
            ("mic1 verified", "mic1 verified\n"+stamp+" mic1 verified"),
            ("m4 verified", "error: lost output\n"+stamp+" m4 verified"),
            (stamp+" + cargo test --locked --offline --lib --features touchkey-feedback",
             "2026-01-01T01:00:00.0000001Z + cargo test --locked --offline --lib --features touchkey-feedback"),
            ("34 NOR interruptions recovered", "33 NOR interruptions recovered"),
            ("PASS freertos-task rollover delay timeout IRQ6 rejected notified", "PASS freertos-task"),
            ("python3 -B -m scripts.runtime_probe", "python3 -B -m scripts.other"),
            ("PASS uart-irq freertos dual rx tx masks fault isolated", "PASS uart-irq freertos dual"),
            ("python3 -B -m scripts.uart_probe", "python3 -B -m scripts.other"),
        ):
            self.assertIn(pattern, original)
            path.write_text(original.replace(pattern, replacement))
            self.assertFalse(ar.report(folder, revision, source)[1], pattern)
        path.write_text(original)

    @patch.dict(cc.CASES)
    def test_full_report_and_fault_skip(self):
        from scripts import ci_details as cd
        revision, source = "a"*40, "b"*64
        checked = (assurance.ROOT/".github/workflows/check.yml").read_text()
        workflow = patch.object(cd, "workflow_at", return_value=checked)
        workflow.start()
        self.addCleanup(workflow.stop)
        url = ar.ACTIONS+"21"
        run = dict(id=21, run_attempt=1, event="push", head_branch="main", head_sha=revision,
                   name="portable-check", path=".github/workflows/check.yml", html_url=url,
                   status="completed", conclusion="success")
        stamp = "2026-01-01T01:00:00Z"
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/"run.json").write_text(json.dumps(run))
            local = dict(base=revision, source=source, checks=dict.fromkeys(ar.LOCAL, "passed"), **local_evidence())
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
                    if cd.SPECIAL[name] == "miri":
                        lines.extend(python_lines(name))
                        lines.extend(["##[group]Run "+cd.MIRI_INSTALL, cd.MIRI_INSTALL, cd.MIRI_SETUP, "##[endgroup]"])
                        command = ar.JOBS[name]["miri"][0]
                        lines.extend(["##[group]Run "+command, "##[endgroup]", cd.MIRI])
                if name == "device-regression":
                    lines.extend(device_commands(checked))
                lines.extend(["##[group]Run python3 -B scripts/assurance.py receipts "+name, *receipt_lines(name), "##[endgroup]",
                              cd.identity(revision, 21, 1, name, "refs/heads/main"), "Post job cleanup."])
                (folder/(name+".log")).write_text("".join(stamp+" "+s+"\n" for s in lines))
            archive = {}
            text, ok = ar.report(folder, revision, source, budgets=archive)
            self.assertTrue(ok, text)
            self.assertIn("QEMU · deferred locally · CI verified", text)
            self.assertIn("Miri · deferred locally · CI verified", text)
            self.assertEqual(sum(map(len, archive["groups"].values())), 110)
            self.assertEqual(archive["revision"], revision)
            self.assertEqual(archive["schema"], 4)
            self.assertEqual(archive["producers"]["signed"]["signed_inputs"], cd.budget_compare.signed_inputs())
            self.assertEqual(archive["producers"].keys(), archive["groups"].keys())
            self.assertEqual(archive["tool_differences"], {})
            self.check_legacy_budgets(folder, revision, source, stamp, checked, archive)
            with patch.object(cd, "workflow_at", return_value=checked.replace("scripts/budget_compare.py", "legacy.py")):
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1])
                self.assertFalse(export)
            self.check_device_suites(folder, revision, source, stamp)
            self.check_ota_interleaving(folder, revision, source, stamp, archive)
            device_log = folder/"device-regression.log"
            baseline = device_log.read_text()
            original_groups = archive["groups"]
            for first, second in (("mh", "signed"), ("digest", "dp"), ("services", "mh")):
                src, dst = (original_groups[g][0]["elf_sha256"] for g in (first, second))
                device_log.write_text(baseline.replace(src, dst))
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1])
                self.assertEqual(export, {})
            model_errors = ("FAIL HARD_FAULT", "FAIL SYSTICK_CONFIG",
                            "Expected only INIT_DATA_ERROR, got 1, ['FAIL HARD_FAULT']",
                            "Replay case 9: expected 9, got (1, ['REF 01'])")
            suite_errors = ("FAIL: test_late_wake", "ERROR: test_late_wake", "OK (skipped=1)",
                            "AssertionError: False is not true", "  test_extra (__main__.ModelFaults.test_extra) ... FAIL",
                            "  test_bad (__main__.Tests.test_bad) (freertos=False) ... \x1b[31mFAIL\x1b[0m")
            for marker in (*model_errors, *suite_errors):
                anchor = "PASS bare 3" if marker in model_errors else f"Ran {len(ev.FAULTS)} tests"
                self.assertIn(anchor, baseline)
                device_log.write_text(baseline.replace(anchor, marker+"\n"+stamp+" "+anchor, 1))
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1])
                self.assertEqual(export, {})
            device_log.write_text(baseline)
            for name in ar.JOBS:
                path = folder/(name+".log")
                text = path.read_text()
                for broken in ("", "  MF_CHECKOUT: failure", "  MF_CHECKOUT: success\\n"+stamp+"   MF_CHECKOUT: success"):
                    path.write_text(text.replace("  MF_CHECKOUT: success", broken))
                    self.assertFalse(ar.report(folder, revision, source)[1])
                if name != "mac-probe-regression":
                    summary = python_lines(name)[-1]
                    for old, new in ((summary, ""), (summary, summary+"\n"+stamp+" "+summary),
                                     ("200 passed", "201 passed"), ("0 deferred", "1 deferred"),
                                     ("Ran 200", "Ran 201"), ("200 passed", "0 passed"), ("OK", "FAILED")):
                        path.write_text(text.replace(old, new, 1))
                        self.assertFalse(ar.report(folder, revision, source)[1])
                path.write_text(text)
            log = folder/"device-regression.log"
            original = log.read_text()
            summary = "psram_1 verified 1 suites, 1 passed, 1 deferred"
            replay = "actual_role_slot_images_resume_and_confirm_or_roll_back: 1 passed, 0 skipped"
            for marker in (summary, replay, "built_images_upgrade_in_both_directions: 1 passed, 0 skipped",
                           "built_role_images_update_and_roll_back_in_each_slot: 1 passed, 0 skipped"):
                self.assertEqual(original.count(marker), 1)
                for replacement in ("", marker+"\n"+stamp+" "+marker, marker.replace("1 passed", "0 passed")):
                    log.write_text(original.replace(marker, replacement))
                    export = {}
                    self.assertFalse(ar.report(folder, revision, source, budgets=export)[1], marker)
                    self.assertEqual(export, {})
            for broken in (original.replace("fixture_scan_1", "wrong_case"), original.replace("ci_cases.py scan_1", "ci_cases.py other"),
                           original.replace(summary, "SWAP").replace(replay, summary).replace("SWAP", replay),
                           original.replace(stamp+" "+replay, "2026-01-01T02:00:00Z "+replay),
                           original.replace(replay, "").replace("built_images_upgrade_in_both_directions: 1", replay+"\n"+stamp+" built_images_upgrade_in_both_directions: 1"),
                           original.replace(replay, replay+"\n"+stamp+" "+replay.split(":")[0]+": 0 passed, 1 skipped")):
                self.assertNotEqual(original, broken)
                log.write_text(broken)
                self.assertFalse(ar.report(folder, revision, source)[1])
            scan = "scan_1 verified 1 suites, 1 passed, 0 deferred"
            flags = next(line for line in original.splitlines() if "RUSTFLAGS=" in line)
            receiver = next(line for line in original.splitlines() if "ci_cases.py receivers_2" in line)
            scan_command = next(line for line in original.splitlines() if "ci_cases.py scan_1" in line)
            dp_command = next(line for line in original.splitlines() if "guide_cases.py --ota dp" in line)
            for broken in (original.replace(flags, ""), original.replace(flags, flags.replace("freertos", "other")),
                           original.replace(scan_command, scan_command+"\n"+dp_command),
                           original.replace(receiver, receiver.replace(stamp, "2026-01-01T02:00:00Z")),
                           original.replace(scan, scan+"\n"+stamp+" test result: FAILED."),
                           original.replace(replay, replay+"\n"+stamp+" test lost ... FAILED"),
                           original.replace(stamp+" "+summary, stamp[:-1]+".550Z "+summary)):
                log.write_text(broken)
                self.assertFalse(ar.report(folder, revision, source)[1])
            first = next(budget_lines())
            for bad in ("", first+"\n"+stamp+" "+first, first.replace("21", "22", 1),
                        first.replace(archive["groups"]["services"][0]["elf_sha256"], "0"*63), first.replace('"load": 512', '"load": -1'),
                        first.replace('"load": 512', '"load": true'), first.replace('"tools":', '"path":"private","tools":')):
                log.write_text(original.replace(first, bad))
                text, ok = ar.report(folder, revision, source)
                self.assertFalse(ok)
                self.assertNotIn("private", text.replace("private CI logs", ""))
            for before, after in (("##[group]Run umask 077", "##[group]Run unrelated"),
                                  ("scripts/profile_budget.py dp", "scripts/profile_budget.py other"),
                                  ('"group": "mh"', '"group": "mh", "other": true'),
                                  ('"task_stacks": 0', '"task_stacks": 777'),
                                  ('"msp": 22272', '"msp": 1'),
                                  ('"load": 512', '"load": 4294967295')):
                self.assertIn(before, original)
                log.write_text(original.replace(before, after, 1))
                self.assertFalse(ar.report(folder, revision, source)[1])
            changed_tools = "\n".join(line.replace('"rustc": "1.0.0"', '"rustc": "1.1.0"')
                                      if '"group": "dp"' in line else line for line in original.splitlines())
            log.write_text(changed_tools)
            export = {}
            note, ok = ar.report(folder, revision, source, budgets=export)
            self.assertTrue(ok, note)
            self.assertIn("not directly comparable", note)
            self.assertEqual(export["tool_differences"], {"rustc": {"1.0.0": ["digest", "mh", "services", "signed"],
                                                                   "1.1.0": ["dp"]}})
            for tool in ("rustc", "cargo", "rust-lld", "clang"):
                invalid = original.replace(f'"{tool}": "1.0.0"', f'"{tool}": "１.０.０"')
                self.assertNotEqual(invalid, original)
                log.write_text(invalid)
                export = {}
                self.assertFalse(ar.report(folder, revision, source, budgets=export)[1])
                self.assertEqual(export, {})
            # The time windows overlap deliberately. Only the owning command can emit a budget.
            rows = archive["groups"]["signed"]
            a, b = rows[:2]
            self.assertEqual((a["slot"], b["slot"]), ("a", "b"))
            other_tools = "\n".join(line.replace("1.0.0", "42.0.0") if '"group": "mh"' in line else line
                                    for line in original.splitlines())
            for bad in (original.replace(b["elf_sha256"], a["elf_sha256"]), other_tools,
                        original.replace('"task_stacks": 33792', '"task_stacks": 0', 1),
                        original.replace(stamp+" "+first, stamp+" ##[group]Run unrelated\n"+stamp+
                                         " ##[endgroup]\n"+stamp+" "+first)):
                self.assertNotEqual(original, bad)
                log.write_text(bad)
                self.assertFalse(ar.report(folder, revision, source)[1])
            offline = folder/"offline-regression.log"
            source_log = offline.read_text()
            other = "cargo +stable miri setup"
            extra = "\n".join(stamp+" "+s for s in ("##[group]Run "+other, "##[endgroup]", "error: Miri setup failed"))
            callback = stamp+" ##[group]Run make callback-miri"
            for change in [source_log.replace(cd.MIRI_SETUP, "other"),
                           source_log.replace(cd.MIRI_SETUP, cd.MIRI_SETUP+"\n"+stamp+" "+other),
                           source_log.replace(callback, extra+"\n"+callback),
                           source_log.replace(cd.MIRI, cd.MIRI+"\n"+stamp+" error: Miri execution failed"),
                           source_log.replace("python_cases full", "python_cases reviewed"),
                           source_log.replace("Ran 200", "FAILED (errors=1)\n"+stamp+" Ran 200"),
                           source_log.replace("Ran 200", "Ran 1 tests in 2s\n"+stamp+" Ran 200"),
                           source_log.replace(stamp+" ##[group]Run python3 -B scripts/assurance.py receipts",
                                              "2025-01-01T01:00:00Z ##[group]Run python3 -B scripts/assurance.py receipts")]:
                self.assertNotEqual(change, source_log)
                offline.write_text(change)
                log.write_text(original)
                self.assertFalse(ar.report(folder, revision, source)[1])
            offline.write_text(source_log)
            for name in ("test_hardfault_is_not_bad_data", "test_exti2_vector"):
                with self.subTest(skipped=name):
                    fault = f"__main__.ModelFaults.{name}) ... "
                    self.assertIn(fault+"ok", original)
                    log.write_text(original.replace(fault+"ok", fault+"skipped", 1))
                    failed_export = {}
                    text, passed = ar.report(folder, revision, source, budgets=failed_export)
                    self.assertFalse(passed)
                    self.assertEqual(failed_export, {})
                    self.assertIn("model faults 39/40", text)
                    self.assertIn(name+" skipped", text)
                    self.assertIn("incomplete or failed · completed/success", text)
