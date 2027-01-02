"""The migration witness must fail closed even when no ARM toolchain is installed."""
import unittest
import copy
import json
import tempfile
from pathlib import Path
from unittest.mock import patch
from subprocess import CompletedProcess

from scripts import check_product as product


class ConsumerTest(unittest.TestCase):
    def test_independent_startup_graph(self):
        fw = Path("/consumer")
        chip = Path("/chip")
        runtime = Path("/runtime")
        graph = ("external-mh1902t v0.1.0 (/consumer)|startup\n|-- mh1902t-chip v0.1.0 (/chip)|\n"
                 "`-- mh1902t-rt v0.1.0 (/runtime)|\n[build-dependencies]\n`-- mh1902t-rt v0.1.0 (/runtime)|\n")
        product.check_mh_features(graph, (), fw, chip, runtime)
        for wrong in (graph.replace("(/runtime)", "(/other)", 1), graph.replace("[build-dependencies]\n", ""),
                      graph.replace("v0.1.0 (/runtime)", "v0.1.1 (/runtime)"), graph.split("[build")[0],
                      graph + "mh1902t-bringup v0.1.0 (/fw)|\n"):
            with self.subTest(graph=wrong), self.assertRaises(ValueError):
                product.check_mh_features(wrong, (), fw, chip, runtime)

    def test_startup_rejects_reserved_and_misrouted_vectors(self):
        symbols = dict(__stack_top=0x20008000, Reset=1, HardFault=3, Unexpected=5, Svc=7,
                       PendSv=9, SysTick=11, Uart1Irq=13, Uart2Irq=15)
        words = [0x20008000, 1, 5, 3, 5, 5, 5, 0, 0, 0, 0, 7, 5, 0, 9, 11] + [5] * 33
        words[22], words[45] = 13, 15
        selected = ("uart1", "uart2")
        product.check_startup_vectors(words, symbols, selected)
        for index in range(49):
            changed = words.copy()
            changed[index] ^= 2
            with self.subTest(slot=index), self.assertRaises(ValueError):
                product.check_startup_vectors(changed, symbols, selected)
        for wrong in (dict(symbols, SysTick=9), dict(symbols, HardFault=2)):
            with self.assertRaises(ValueError):
                product.check_startup_vectors(words, wrong, selected)
        with self.assertRaises(ValueError):
            product.check_startup_vectors(words, symbols, ("uart1",))

    def test_reference_traps_are_explicit_and_cannot_alias_a_live_handler(self):
        symbols = dict(__stack_top=0x20010000, Reset=1, HardFault=3, Unexpected=5, Svc=5,
                       PendSv=5, SysTick=11)
        words = [0x20010000, 1, 5, 3, 5, 5, 5, 0, 0, 0, 0, 5, 5, 0, 5, 11] + [5] * 33
        with self.assertRaises(ValueError):
            product.check_startup_vectors(words, symbols, ())
        product.check_startup_vectors(words, symbols, (), bare_traps=True)
        for name, slot in (("PendSv", 14), ("Svc", 11), ("SysTick", 15)):
            modified = words.copy()
            modified[slot] = 3
            with self.assertRaises(ValueError):
                product.check_startup_vectors(modified, dict(symbols, **{name: 3}), (), bare_traps=True)

    def test_explicit_timer_and_exti_ownership(self):
        symbols = dict(__stack_top=0x20010000, Reset=1, HardFault=3, Unexpected=5, Svc=7,
                       PendSv=9, SysTick=11, Timer0=13, Exti2Irq=15)
        words = [0x20010000, 1, 5, 3, 5, 5, 5, 0, 0, 0, 0, 7, 5, 0, 9, 11] + [5] * 33
        words[25], words[31] = 13, 15
        owners = ("timer0", "exti2")
        product.check_startup_vectors(words, symbols, owners)
        for subset in ((), owners[:1], owners[1:]):
            with self.assertRaises(ValueError):
                product.check_startup_vectors(words, symbols, subset)
        words[25], words[31] = words[31], words[25]
        with self.assertRaises(ValueError):
            product.check_startup_vectors(words, symbols, owners)

    def test_standalone_chip_consumer(self):
        import tomllib

        sample = product.ROOT / "examples/external-mh1902t"
        self.assertTrue((sample / "Cargo.lock").is_file(), "missing independent frozen MH1902T consumer")
        manifest = tomllib.loads((sample / "Cargo.toml").read_text())
        self.assertIn("workspace", manifest)
        self.assertEqual(set(manifest["dependencies"]), {"mh1902t-chip", "mh1902t-rt"})
        self.assertFalse(manifest["dependencies"]["mh1902t-chip"]["default-features"])
        template = {"version": "=0.1.0", "path": "../../devices/runtimes/mh1902t-rt",
                    "default-features": False, "optional": True}
        self.assertEqual(manifest["dependencies"]["mh1902t-rt"], template)
        self.assertEqual(manifest["build-dependencies"], {"mh1902t-rt": template})
        self.assertEqual(manifest["features"], {"default": [], "uart1": ["mh1902t-chip/uart1"],
                                                "uart2": ["mh1902t-chip/uart2"], "startup": ["dep:mh1902t-rt"]})
        self.assertEqual(manifest["bin"][0]["required-features"], ["startup"])
        source = "\n".join((sample / name).read_text() for name in ("src/lib.rs", "src/standalone.rs", "build.rs"))
        for private in ("bringup", "#[path", "include!", "include_str!", "include_bytes!"):
            self.assertNotIn(private, source)

    def test_forwarding_and_unexpected_dependency(self):
        graph = "external-mh1902t v0.1.0 (/product)|uart2\nmh1902t-chip v0.1.0 (/chip)|uart2\n"
        product.check_mh_features(graph, ("uart2",), Path("/product"), Path("/chip"))
        for wrong in (graph.replace("/chip", "/other"), graph.replace("|uart2", "|uart1", 1),
                      graph.replace("/chip)|uart2", "/chip)|default,uart2"),
                      graph + "other v0.1.0 (/other)|\n"):
            with self.subTest(graph=wrong), self.assertRaises(ValueError):
                product.check_mh_features(wrong, ("uart2",), Path("/product"), Path("/chip"))


class MigrationTest(unittest.TestCase):
    def setUp(self):
        from scripts import migration_baseline
        self.m = migration_baseline

    def test_failures_must_have_the_expected_cause(self):
        line = "rust-lld: error: cannot find entry symbol Reset; not setting start address"
        self.m.expect_failure(CompletedProcess([], 101, "", "  = note: " + line + "\n"), line)
        for status, out, err in ((0, "", line), (-9, "", line), (101, line, ""),
                                 (101, "", "error: missing toolchain"), (101, "", line.replace("Reset", "Reset2")),
                                 (101, "", line + "\nrust-lld: error: unrelated unresolved symbol"),
                                 (101, "", line + "\nerror[E0425]: unrelated"),
                                 (101, "", line + "\nerror: unrelated compiler failure"),
                                 (101, "", line + "\n= note: " + line)):
            with self.subTest(status=status, err=err), self.assertRaises(ValueError):
                self.m.expect_failure(CompletedProcess([], status, out, err), line)

    def test_variants_are_complete_and_unique(self):
        mh = {("mh1902t", mode, runtime, ports)
              for mode in ("sdk-reference", "sdk-replay") for runtime in ("bare", "freertos")
              for ports in ("off", "uart1", "uart2", "uart1+uart2")}
        mh.update(("mh1902t", "offline-model", runtime, "off") for runtime in ("bare", "freertos"))
        fr = {(chip, "heartbeat", runtime, "off") for chip in ("fr8026d", "fr8029dp")
              for runtime in ("bare", "freertos")}
        fr.update(("fr8029d", "xip", runtime, "off") for runtime in ("bare", "freertos"))
        fr.update({("fr8029d", "xip-event-dle", "freertos", "off"), ("fr8029dp", "ble-scan", "freertos", "off"),
                   ("fr8029dp", "ab-ota", "freertos", "off")})
        self.assertCountEqual([p.key for p in self.m.variants()], mh | fr)

    def test_tree_redaction_preserves_features_and_rejects_foreign_paths(self):
        raw = f"0demo v0.1.0 ({product.ROOT}/examples/external-mh1902t)|uart2\n1other v2.3.0|a,b\n"
        self.assertEqual(self.m.normalize_tree(raw),
                         ["0demo v0.1.0 (examples/external-mh1902t)|uart2", "1other v2.3.0|a,b"])
        for wrong in (raw.replace(str(product.ROOT), "/unrelated"), raw.replace("external-", "../external-"),
                      raw.replace(str(product.ROOT), "file:///checkout"), ""):
            with self.subTest(reason="foreign path or empty tree"), self.assertRaises(ValueError):
                self.m.normalize_tree(wrong)

    def test_profile_budget_is_checked_even_when_both_reports_agree(self):
        reference = json.loads(self.m.BASE.read_text())
        expected = {("mh1902t", "sdk-reference", "freertos", "uart1+uart2"): (32768, 63488, [1024, 1024], [68, 68]),
                    ("fr8029dp", "ble-scan", "freertos", "off"): (18432, 4096, [1024, 2048], [68, 68]),
                    ("fr8029d", "xip-event-dle", "freertos", "off"): (81920, 2560, [1024, 16384], [76, 76])}
        for item in reference["rows"]:
            if tuple(item["key"]) in expected:
                self.assertEqual((item.get("image_limit"), item.get("static_limit"), item["task_stacks"], item["tcb"]),
                                 expected.pop(tuple(item["key"])))
        self.assertFalse(expected)
        for change in (dict(load=0), dict(static=10**9), dict(overlay=1), dict(tcb=[68, 68]),
                       dict(elf_sha256="bad"), dict(qemu=["unverified"]), dict(msp=True),
                       dict(ram={"free": 40, "largest_gap": 42}), dict(static_limit=True)):
            sample = copy.deepcopy(reference)
            sample["rows"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.m.compare(sample, sample)

    def test_replay_overlay_has_its_own_file_and_memory_extent(self):
        class Header(dict):
            name = ".sim"

            def data(self):
                return bytes(self["p_filesz"])

        segment = Header(p_type="PT_LOAD", p_vaddr=0x100000, p_paddr=0x100000, p_flags=5,
                         p_filesz=16, p_memsz=16, p_offset=24)
        section = Header(sh_addr=0x100000, sh_offset=24, sh_size=16, sh_flags=6, sh_type="SHT_PROGBITS")
        self.m.check_overlay(segment, section)
        for corrupt in (dict(p_memsz=20), dict(p_filesz=20), dict(p_offset=23), dict(p_paddr=0x100004),
                        dict(p_vaddr=0x100004), dict(p_flags=7)):
            with self.subTest(corrupt=corrupt), self.assertRaises(ValueError):
                self.m.check_overlay(Header(segment, **corrupt), section)
        for corrupt in (dict(sh_size=12), dict(sh_offset=28), dict(sh_type="SHT_NOBITS"), dict(sh_flags=3)):
            with self.subTest(corrupt=corrupt), self.assertRaises(ValueError):
                self.m.check_overlay(segment, Header(section, **corrupt))

    def test_source_identity_includes_pending_code_without_self_reference(self):
        with tempfile.TemporaryDirectory() as d, patch.object(product, "ROOT", Path(d)):
            root = Path(d)
            (root / "scripts/probes").mkdir(parents=True)
            files = ["chip.rs", "scripts/probes/migration-baseline.json", "scripts/probes/migration-runtime.json",
                     "scripts/probes/migration-build.json", "scripts/probes/migration-tasks.json",
                     "scripts/probes/migration-uart.json", "scripts/probes/migration-pins.json",
                     "scripts/probes/migration-exti.json", "embedded-skills.lock.json"]
            for name in files:
                (root / name).write_bytes(b"first")
            def git(*args, **kwargs):
                return "a"*40 if "rev-parse" in args[0] else "\0".join(files).encode() + b"\0"

            with patch.object(product.subprocess, "check_output", side_effect=git):
                before = self.m.capture_identity()
                for name in files[1:]:
                    (root / name).write_bytes(b"derived")
                self.assertEqual(self.m.capture_identity(), before)
                (root / "chip.rs").write_bytes(b"changed")
                after = self.m.capture_identity()
                self.assertEqual(before["head"], after["head"])
                self.assertNotEqual(before["source_sha256"], after["source_sha256"])

    def test_local_repeat_preserves_the_anchor_and_strict_default(self):
        original = json.loads(self.m.BASE.read_text())
        local = copy.deepcopy(original)
        local["capture"]["head"] = "b"*40
        local["rows"][0]["elf_sha256"] = "c"*64
        with self.assertRaises(ValueError):
            self.m.compare(original, local)
        self.m.check_local_reference(original, local)
        self.m.compare(local, copy.deepcopy(local))
        for mutate in (lambda r: r.update(framework="d"*40),
                       lambda r: r["capture"].update(source_sha256="e"*64),
                       lambda r: r["capture"].update(collector_sha256="f"*64),
                       lambda r: r["inputs"].clear(),
                       lambda r: r["rows"][0].update(load=100),
                       lambda r: r["rows"][0]["tree"].append("other")):
            wrong = copy.deepcopy(local)
            mutate(wrong)
            with self.assertRaises(ValueError):
                self.m.check_local_reference(original, wrong)
        other = copy.deepcopy(local)
        other["rows"][0]["payload_sha256"] = "c"*64
        with self.assertRaises(ValueError):
            self.m.compare(local, other)

    def test_repeat_checks_the_fresh_capture_even_when_elf_is_identical(self):
        local = json.loads(self.m.BASE.read_text())
        for field in ("source_sha256", "collector_sha256"):
            changed = copy.deepcopy(local)
            changed["capture"][field] = "a"*64
            # Changed sources can still reproduce the historical ELF in the default mode.
            self.m.compare(local, changed)
            with self.subTest(field=field), patch.object(self.m, "collect", return_value=changed), \
                    patch.object(self.m, "exti_reference", return_value=local), \
                    patch("sys.argv", ["probe", "--against", str(self.m.BASE)]), \
                    self.assertRaisesRegex(ValueError, field):
                self.m.main()

    def test_record_cannot_overwrite_or_certify_an_existing_file(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "old.json"
            path.write_text("retained")
            with patch.object(self.m, "collect") as collect, patch("sys.argv", ["probe", "--record", str(path)]):
                with self.assertRaises(FileExistsError):
                    self.m.main()
                collect.assert_not_called()
            self.assertEqual(path.read_text(), "retained")

    def test_public_consumer_artifact_is_for_the_requested_target(self):
        with tempfile.TemporaryDirectory() as base:
            out = Path(base)
            lib = out / product.MH_TARGET / "release/libexternal_mh1902t.rlib"
            lib.parent.mkdir(parents=True)
            lib.write_bytes(b"archive")
            item = dict(reason="compiler-artifact", target={"name": "external_mh1902t", "kind": ["lib"]},
                        filenames=[str(lib)])
            product.check_mh_artifact(json.dumps(item), out)
            for wrong in (dict(item, filenames=[str(out / lib.name)]), dict(item, target={"name": "other"}),
                          dict(item, filenames=[]), dict(item, reason="compiler-message")):
                with self.assertRaises(ValueError):
                    product.check_mh_artifact(json.dumps(wrong), out)
            lib.unlink()
            with self.assertRaises(ValueError):
                product.check_mh_artifact(json.dumps(item), out)

    def test_pins_control_locks_only_existing_uart_images(self):
        m = self.m
        before = m.uart_reference()
        after = m.pins_reference()
        self.assertEqual(after, before | {"capture": after["capture"], "rows": after["rows"]})
        gain = {("sdk-reference", "bare"): (76, 116, 116), ("sdk-replay", "bare"): (72, 112, 120),
                ("sdk-reference", "freertos"): (72, 112, 120), ("sdk-replay", "freertos"): (72, 112, 168)}
        for old, new in zip(before["rows"], after["rows"], strict=True):
            chip, mode, runtime, ports = old["key"]
            if chip != "mh1902t" or ports == "off":
                self.assertEqual(old, new)
                continue
            increase = gain[mode, runtime][("uart1", "uart2", "uart1+uart2").index(ports)]
            self.assertEqual(new["load"] - old["load"], increase)
            fields = {"load", "segments", "sections", "elf_sha256", "payload_sha256"}
            if mode == "sdk-replay":
                fields.add("overlay")
            self.assertEqual({k for k in old if old[k] != new[k]}, fields)
        delta = json.loads(m.PINS.read_text())
        next(iter(delta["layout"].values()))["load"] += 4
        with self.assertRaises(ValueError):
            m.apply_pins_delta(m.UART.read_bytes(), delta)

    def test_exti_template_preserves_every_default_image(self):
        m = self.m
        before = m.pins_reference()
        after = m.exti_reference()
        self.assertEqual(after["inputs"], m.inputs())
        self.assertEqual(after["inputs"], before["inputs"] | {m.STARTUP: m.EXTI_STARTUP_SHA256})
        self.assertEqual(after, before | {"inputs": after["inputs"], "capture": after["capture"]})
        pins = m.PINS.read_bytes()
        delta = json.loads(m.EXTI.read_text())
        with self.assertRaises(ValueError):
            m.apply_exti_delta(pins + b" ", delta)
        for change in ({"elf_sha256": {"mh1902t/sdk-reference/bare/off": "a"*64}},
                       {"payload_sha256": {}}, {"inputs": {m.STARTUP: "b"*64}},
                       {"inputs": delta["inputs"] | {"other": "c"*64}},
                       {"capture": delta["capture"] | {"head": "d"*40}}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                m.apply_exti_delta(pins, delta | change)

    def test_uart_delta_only_changes_mh_enabled_ports_and_measured_layout(self):
        before = self.m.task_reference()
        after = self.m.uart_reference()
        self.m.compare(after, after)
        self.assertEqual(after["inputs"], self.m.pins_reference()["inputs"])
        self.assertEqual(after["rejections"], before["rejections"])
        for name, digest in before["inputs"].items():
            if name not in self.m.UART_INPUTS:
                self.assertEqual(after["inputs"][name], digest)
        selected = {("mh1902t", mode, runtime, ports)
                    for mode in ("sdk-reference", "sdk-replay") for runtime in ("bare", "freertos")
                    for ports in ("uart1", "uart2", "uart1+uart2")}
        # UART1, UART2, both. Replay growth is entirely in the simulator overlay.
        growth = {("sdk-reference", "bare"): (344, 344, 704), ("sdk-reference", "freertos"): (340, 348, 692),
                  ("sdk-replay", "bare"): (360, 344, 776), ("sdk-replay", "freertos"): (340, 344, 740)}
        for old, new in zip(before["rows"], after["rows"], strict=True):
            key = tuple(old["key"])
            if key not in selected:
                self.assertEqual(old, new)
                continue
            selected.remove(key)
            root, chip, rt, *tail = old["tree"]
            features = key[-1].replace("+", ",")
            edge = "|--" if key[2] == "freertos" else "`--"
            child = "|   " if key[2] == "freertos" else "    "
            self.assertEqual(new["tree"], [
                root, chip, rt.replace("`--", "|--"),
                f"{edge} mh1902t-uart-irq v0.1.0 (devices/runtimes/mh1902t-uart-irq)|{features}",
                f"{child}`-- mh1902t-chip v0.1.0 (devices/chips/megahunt/mh1902t)|default,{features}",
                *tail])
            size = growth[key[1:3]][("uart1", "uart2", "uart1+uart2").index(key[-1])]
            self.assertEqual(new["load"] - old["load"], size)
            replay = key[1] == "sdk-replay"
            self.assertEqual(new["overlay"] - old["overlay"], size if replay else 0)
            code = ".sim " if replay else ".text "
            self.assertEqual([s for s in old["sections"] if not s.startswith(code)],
                             [s for s in new["sections"] if not s.startswith(code)])
            if replay:
                self.assertEqual(new["segments"][1:], old["segments"][1:])
            allowed = {"tree", "elf_sha256", "payload_sha256", "sections", "segments", "load", "overlay"}
            self.assertEqual(new.keys(), old.keys())
            self.assertEqual({k: new[k] for k in old.keys() - allowed},
                             {k: old[k] for k in old.keys() - allowed})
            self.assertNotEqual(old["elf_sha256"], new["elf_sha256"])
            self.assertNotEqual(old["payload_sha256"], new["payload_sha256"])
        self.assertFalse(selected)

    def test_uart_delta_cannot_substitute_evidence_or_expand_to_other_profiles(self):
        tasks = self.m.TASKS.read_bytes()
        delta = json.loads(self.m.UART.read_bytes())
        key = "mh1902t/sdk-replay/freertos/uart1+uart2"
        off = "mh1902t/sdk-reference/bare/off"
        fr = "fr8029d/xip/freertos/off"
        before = {"/".join(row["key"]): row for row in self.m.task_reference()["rows"]}
        for mutate in (lambda d: d.update(tasks_sha256="0"*64),
                       lambda d: d["capture"].update(head=self.m.REVISION),
                       lambda d: d["inputs"].pop("scripts/probes/uart-irq/main.rs"),
                       lambda d: d["inputs"].update({"devices/runtimes/freertos/verify.rs": "a"*64}),
                       lambda d: d.update(tree=[]), lambda d: d["elf_sha256"].popitem(),
                       lambda d: d["payload_sha256"].popitem(),
                       lambda d: d["elf_sha256"].update({off: "b"*64}),
                       lambda d: d["payload_sha256"].update({fr: "c"*64}),
                       lambda d: d["elf_sha256"].update({key: before[key]["elf_sha256"]}),
                       lambda d: d["payload_sha256"].update({key: "invalid"}),
                       lambda d: d["layout"].popitem(),
                       lambda d: d["layout"].update({fr: {"load": 1000}}),
                       lambda d: d["layout"].update({off: {"load": 1200}}),
                       lambda d: d["layout"][key].update(load=delta["layout"][key]["load"] + 4),
                       lambda d: d["layout"][key]["sections"].pop(),
                       lambda d: d["layout"][key]["segments"].reverse(),
                       lambda d: d["layout"][key].update(static=1024),
                       lambda d: d["layout"][key].update(static_limit=65536),
                       lambda d: d["layout"][key].update(vectors=192),
                       lambda d: d["layout"][key].update(qemu=[])):
            changed = copy.deepcopy(delta)
            mutate(changed)
            with self.subTest(change=mutate), self.assertRaises(ValueError):
                self.m.apply_uart_delta(tasks, changed)
        with self.assertRaises(ValueError):
            self.m.apply_uart_delta(tasks + b" ", delta)

    def test_task_delta_keeps_fr_bare_and_all_resource_and_replay_records(self):
        before = self.m.build_reference()
        after = self.m.task_reference()
        self.m.compare(after, after)
        self.assertEqual(self.m.sha(self.m.TASKS.read_bytes()), self.m.TASKS_SHA256)
        self.assertEqual(after["rejections"], before["rejections"])
        for name, digest in before["inputs"].items():
            if name not in self.m.TASK_INPUTS:
                self.assertEqual(after["inputs"][name], digest)
        payloads = set()
        for original, row in zip(before["rows"], after["rows"], strict=True):
            if row["key"][0] != "mh1902t" or row["key"][2] != "freertos":
                self.assertEqual(original, row)
                continue
            prefix, chip, rt, *build = original["tree"]
            tree = [prefix, chip, rt.replace("`--", "|--"),
                    "`-- moteframe-runtime-freertos v0.1.0 (devices/runtimes/freertos-runtime)|", *build]
            self.assertEqual(row, dict(original, tree=tree, elf_sha256=row["elf_sha256"],
                                       payload_sha256=row["payload_sha256"]))
            if original["payload_sha256"] != row["payload_sha256"]:
                payloads.add("/".join(row["key"]))
        self.assertEqual(payloads, {"mh1902t/sdk-reference/freertos/uart1",
                                    "mh1902t/sdk-replay/freertos/uart1+uart2"})

    def test_task_delta_rejects_extra_edges_or_digests_and_missing_evidence(self):
        build = self.m.BUILD.read_bytes()
        delta = json.loads(self.m.TASKS.read_bytes())
        for mutate in (lambda d: d.update(build_sha256="a"*64), lambda d: d.update(tree=[]),
                       lambda d: d["inputs"].pop("devices/runtimes/freertos/moteframe_freertos.h"),
                       lambda d: d["inputs"].update({"devices/runtimes/freertos/verify.rs": "a"*64}),
                       lambda d: d["elf_sha256"].popitem(), lambda d: d["payload_sha256"].popitem(),
                       lambda d: d["elf_sha256"].update({"fr8029d/xip/freertos/off": "c"*64}),
                       lambda d: d["elf_sha256"].update({"mh1902t/offline-model/bare/off": "b"*64}),
                       lambda d: d["payload_sha256"].update({"mh1902t/sdk-reference/freertos/uart2": "b"*64}),
                       lambda d: d["capture"].update(head=self.m.REVISION)):
            changed = copy.deepcopy(delta)
            mutate(changed)
            with self.subTest(change=mutate), self.assertRaises(ValueError):
                self.m.apply_task_delta(build, changed)
        with self.assertRaises(ValueError):
            self.m.apply_task_delta(build + b" ", delta)

    def test_build_delta_only_changes_mh_freertos_host_edges_and_file_identity(self):
        before = self.m.runtime_reference()
        after = self.m.build_reference()
        self.m.compare(after, after)
        self.assertEqual(before["rejections"][:-1], after["rejections"][:-1])
        self.assertEqual(after["rejections"][-1], "shadowed-bridge")
        for original, row in zip(before["rows"], after["rows"], strict=True):
            if row["key"][0] != "mh1902t" or row["key"][2] != "freertos":
                self.assertEqual(original, row)
                continue
            self.assertEqual(row["tree"][:-2], original["tree"][:-1])
            self.assertEqual(row["tree"][-2], original["tree"][-1].replace("`--", "|--"))
            self.assertEqual(row["tree"][-1], "`-- moteframe-firmware-build v0.1.0 (devices/runtimes/freertos)|")
            self.assertEqual(row, dict(original, tree=row["tree"], elf_sha256=row["elf_sha256"]))
        for mutate in (lambda d: d.update(runtime_sha256="a"*64),
                       lambda d: d.update(payload_sha256={}), lambda d: d.update(tree=[]),
                       lambda d: d["inputs"].update({"devices/runtimes/freertos/verify.rs": "a"*64}),
                       lambda d: d["inputs"].popitem(), lambda d: d["elf_sha256"].popitem(),
                       lambda d: d["elf_sha256"].update({"fr8029d/xip/freertos/off": "d"*64}),
                       lambda d: d["elf_sha256"].update({"mh1902t/offline-model/bare/off": "b"*64}),
                       lambda d: d["capture"].update(head="a"*40)):
            delta = json.loads(self.m.BUILD.read_bytes())
            mutate(delta)
            with self.subTest(change=mutate), self.assertRaises(ValueError):
                self.m.apply_build_delta(self.m.RUNTIME.read_bytes(), delta)

    def test_stage_one_cannot_rewrite_layout_or_fr(self):
        base = json.loads(self.m.BASE.read_bytes())
        current = self.m.runtime_reference()
        self.m.compare(current, current)
        for original, row in zip(base["rows"], current["rows"], strict=True):
            if original["key"][0] != "mh1902t":
                self.assertEqual(original, row)
            else:
                allowed = {"tree", "elf_sha256", "payload_sha256"}
                self.assertEqual(row.keys(), original.keys())
                self.assertEqual({k: v for k, v in row.items() if k not in allowed},
                                 {k: v for k, v in original.items() if k not in allowed})
        delta = json.loads(self.m.RUNTIME.read_bytes())
        for mutate in (lambda d: d.update(base_sha256="c"*64), lambda d: d.update(load=1),
                       lambda d: d["inputs"].update({"devices/runtimes/freertos/verify.rs": "d"*64}),
                       lambda d: d["inputs"].popitem(), lambda d: d["elf_sha256"].popitem(),
                       lambda d: d["elf_sha256"].update({"fr8029d/xip/bare/off": "d"*64}),
                       lambda d: d["payload_sha256"].update({"mh1902t/offline-model/bare/off": "b"*64}),
                       lambda d: d["payload_sha256"].popitem(), lambda d: d["capture"].update(head="a"*40)):
            wrong = copy.deepcopy(delta)
            mutate(wrong)
            with self.assertRaises(ValueError):
                self.m.apply_runtime_delta(self.m.BASE.read_bytes(), wrong)
        with self.assertRaises(ValueError):
            self.m.apply_runtime_delta(self.m.BASE.read_bytes() + b" ", delta)
        changed = copy.deepcopy(current)
        changed["rows"][0]["tree"].pop()
        with self.assertRaises(ValueError):
            self.m.compare(current, changed)

    def test_captured_baseline_rejects_substitution_and_drift(self):
        path = product.ROOT / "scripts/probes/migration-baseline.json"
        self.assertTrue(path.is_file(), "missing reviewed baseline data")
        original = json.loads(path.read_text())
        self.m.compare(original, original)
        for mutator in (
            lambda obj: obj["rows"].pop(),
            lambda obj: obj["rows"].__setitem__(1, obj["rows"][0]),
            lambda obj: obj["rows"][0].update(load=0),
            lambda obj: obj["rows"][-1].update(port="ARM_CM3"),
            lambda obj: obj["rows"][0]["tree"].append("1unexpected v0.1.0|"),
            lambda obj: obj["rows"][0].update(payload_sha256="0"*64),
            lambda obj: obj["tools"].update(clang="0.0.1"),
            lambda obj: obj.update(kernel="0"*40),
            lambda obj: obj["rejections"].pop(),
        ):
            sample = copy.deepcopy(original)
            mutator(sample)
            with self.assertRaises(ValueError):
                self.m.compare(original, sample)
        with self.assertRaises(ValueError):
            self.m.compare(sample, sample)


class LayoutPolicyTests(unittest.TestCase):
    def setUp(self):
        from scripts.mh1902t_layout import Layout
        self.layout = Layout(flash=(0x01000000, 0x01080000), image_start=0x01008000,
                             image_bytes=128 * 1024, ram=(0x20000000, 0x20010000),
                             msp_bytes=2048, runtime="bare", irqs=("uart1", "uart2", "exti2"),
                             reserved=((0x01001000, 0x01008000), (0x01028000, 0x01048000)))

    def test_reject_ambiguous_or_unusable_windows(self):
        from dataclasses import replace
        for changes in (dict(image_start=0x01000000, reserved=()), dict(image_start=0x01008080),
                        dict(image_bytes=0), dict(image_bytes=0xffffffff), dict(image_bytes=True),
                        dict(flash=(0x01000000, 0x01027fff)), dict(flash=(0, 0x2000000)),
                        dict(reserved=((0x01027fff, 0x01030000),)),
                        dict(reserved=((0x01030000, 0x01040000), (0x01034000, 0x01050000))),
                        dict(reserved=((0x01080000, 0x01081000),)),
                        dict(ram=(0x20000000, 0x20000000)), dict(ram=(0x20000000, 0x20020008)),
                        dict(msp_bytes=65536), dict(msp_bytes=7), dict(msp_bytes=-8),
                        dict(bare_traps=1), dict(runtime="freertos", bare_traps=True, tasks={"idle": (1024, 76)}),
                        dict(min_free_ram=-1), dict(min_free_ram=65536), dict(min_free_ram=False),
                        dict(irqs=("uart2", "uart2")), dict(irqs=("irq16",)), dict(runtime="freertos"),
                        dict(runtime="freertos", tasks={"worker": (1024, 76), "idle": (0, 76)}),
                        dict(runtime="bare", tasks={"worker": (1024, 76)})):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                replace(self.layout, **changes).validate()

    def test_synthetic_link_starts_are_overrides_not_chip_defaults(self):
        from scripts.layout_probe import Layout, policy, LIMIT
        for base in (0x01001000, 0x01008000, 0x01010000, 0x01080000 - LIMIT):
            for runtime in ("bare", "freertos"):
                parsed = Layout.parse(policy(runtime, base))
                self.assertEqual((parsed.image_start, parsed.runtime, parsed.image_bytes),
                                 (base, runtime, 128 * 1024))
        for base in (0, 0x01000000, 0x01008004, 0x01060000 + 256, 0x100000):
            with self.assertRaises(ValueError):
                Layout.parse(policy("bare", base))

    def test_synthetic_scratch_excludes_partial_and_complete_image_overlap(self):
        from scripts.layout_probe import Layout, policy
        for runtime in ("bare", "freertos"):
            for base in (0x01020100, 0x01040000, 0x01040F00):
                self.assertEqual(Layout.parse(policy(runtime, base)).image_start, base)
                with self.assertRaisesRegex(ValueError, "overlaps synthetic scratch"):
                    policy(runtime, base, qspi_model=True)
            for base in (0x01020000, 0x01041000):
                self.assertEqual(Layout.parse(policy(runtime, base, qspi_model=True)).image_start, base)
            for base in (0x01008100, 0x01040000, 0x01050000, 0x01060000):
                with self.assertRaises(ValueError):
                    policy(runtime, base, ota=True)
            for base in (0x01008000, 0x01010000, 0x01020000):
                parsed = Layout.parse(policy(runtime, base, ota=True))
                self.assertEqual(parsed.image_start, base)
                self.assertEqual(parsed.msp_bytes, 32768 if runtime == "bare" else 2048)
                if runtime == "freertos":
                    self.assertEqual(parsed.tasks["worker"], [32768, 76])

    def test_fixed_consumer_policy_and_relocated_model_are_distinct(self):
        from dataclasses import replace
        from scripts.mh1902t_layout import Layout
        self.layout.validate()
        model = replace(self.layout, image_start=0x100000, flash=(0x100000, 0x120000), reserved=())
        with self.assertRaises(ValueError):
            model.validate()
        model.validate(simulation=True)
        with self.assertRaises(ValueError):
            self.layout.validate(simulation=True)
        policy = b"""flash=[0x1000000,0x1080000]
image_start=0x1008000
image_bytes=131072
ram=[0x20000000,0x20010000]
msp_bytes=2048
irqs=["uart1", "uart2", "exti2"]
runtime="freertos"
[tasks]
idle=[1024,76]
worker=[1024,76]
"""
        self.assertEqual(Layout.parse(policy).tasks["worker"], [1024, 76])
        for corrupt in (b"unexpected=0\n" + policy, policy.replace(b"ram=", b"rams="),
                        policy.replace(b"msp_bytes=2048", b'msp_bytes="2048"'),
                        policy.replace(b"[1024,76]", b"[1024]"), b"simulation=true\n" + policy):
            with self.assertRaises(ValueError):
                Layout.parse(corrupt)


class BootConsumerTest(unittest.TestCase):
    def test_independent_loader_rejects_unreviewed_registry_pin(self):
        from scripts import boot_probe
        boot_probe.verify_lock()
        source = (boot_probe.SOURCE / "boot.lock").read_text()
        with tempfile.TemporaryDirectory() as directory:
            pin = Path(directory) / "boot.lock"
            pin.write_text(source.replace('checksum = "', 'checksum = "ff', 1))
            with patch.object(boot_probe, "SOURCE", Path(directory)), self.assertRaisesRegex(
                    ValueError, "unreviewed"):
                boot_probe.verify_lock()

    def test_install_replay_requires_identical_debug_and_release_output(self):
        from scripts import boot_probe
        size = 32 + 147 + 4 * (0x76000 - boot_probe.ORIGIN)
        a = bytes(size)
        with patch.object(boot_probe.ota_probe, "payload", return_value=b"app"), patch.object(
                boot_probe, "cargo", side_effect=[a, a[:-1] + b"x"]), self.assertRaisesRegex(
                    ValueError, "inconsistent frozen boot"):
            boot_probe.exercise(Path("/standalone"), b"", {}, boot_probe.TARGET, "bare")


class SramDiagnosticTest(unittest.TestCase):
    def test_isolated_consumer_never_resolves_a_writer_or_reference_runtime(self):
        from scripts import sram_probe as probe
        work = Path("/consumer")
        graph = (f"sram-diagnostic v0.0.0 ({work})|\n"
                 f"`-- mh1902t-chip v0.1.0 ({probe.CHIP})|qspi-discovery,qspi-read\n")
        probe.check_graph(graph, work)
        for altered in (graph.replace("qspi-read", "qspi-model,qspi-read"),
                        graph.replace("qspi-discovery,", ""), graph.replace(str(probe.CHIP), "/another"),
                        graph + "mh1902t-bringup v0.1.0 (/fw)|\n"):
            with self.assertRaisesRegex(ValueError, "diagnostic graph"):
                probe.check_graph(altered, work)

    def test_all_sram_vectors_and_stack_are_exact(self):
        from scripts import sram_image as image
        start = image.START
        entry, trap = start + 197, start + 241
        words = [image.TOP, entry] + [0 if i in (7, 8, 9, 10, 13) else trap for i in range(2, 49)]
        image.vectors(words, entry, trap)
        for i in range(len(words)):
            for bad in (0x01001001, words[i] ^ 1, words[i] ^ 8):
                changed = words.copy()
                changed[i] = bad
                with self.subTest(vector=i, value=bad), self.assertRaises(ValueError):
                    image.vectors(changed, entry, trap)
        for pc, handler in ((entry, entry), (entry & ~1, trap), (entry, image.TOP - 1)):
            with self.assertRaises(ValueError):
                image.vectors([image.TOP, pc] + [handler if v else 0 for v in words[2:]], pc, handler)

    def test_sram_runtime_excludes_the_entire_reserved_image_and_msp(self):
        from scripts import sram_image as image
        for resident in (4724, 8192):
            self.assertEqual(image.memory(resident), dict(
                reserved_image=8192, stack=4096, free=36864, largest_gap=36864))
        for resident in (0, 8193, 49152):
            with self.assertRaises(ValueError):
                image.memory(resident)

    def test_diagnostic_reports_are_bound_to_case_and_stop_point(self):
        from scripts import sram_probe as probe
        cases = list(probe.cases())
        self.assertEqual(len(cases), 48)
        self.assertEqual(len({case.name for case in cases}), len(cases))
        self.assertEqual(len({case.request for case in cases}), len(cases))
        for case in cases:
            with self.subTest(case=case.name):
                self.assertEqual(len(case.request), probe.INPUT_BYTES)
                probe.check_report(case, case.expected)
                changed = bytearray(case.expected)
                for offset in range(0, len(changed), 4):
                    changed[offset] ^= 1
                    with self.assertRaises(ValueError):
                        probe.check_report(case, bytes(changed))
                    changed[offset] ^= 1
                with self.assertRaises(ValueError):
                    probe.check_report(case, case.expected[:-1])


if __name__ == "__main__":
    unittest.main()
