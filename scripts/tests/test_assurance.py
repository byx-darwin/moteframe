"""Counterexamples for delivery checks. No physical devices or external inputs."""
import copy
import json
from pathlib import Path
import unittest

from scripts import contract_review, delivery

ROOT = Path(__file__).resolve().parents[2]


class Assurance(unittest.TestCase):
    def test_interval_collision(self):
        from devices.scripts.firmware_budget import disjoint
        disjoint([(8, 4), (12, 4)])
        for spans in [[(8, 4), (8, 4)], [(8, 8), (12, 1)], [(0xffffffff, 2)], [(-1, 1)]]:
            with self.assertRaises(ValueError):
                disjoint(spans)
        with self.assertRaises(ValueError):
            disjoint([(8, 4), (40, 4)], [(40, 48, 8)])

    def test_closing_exception(self):
        revision = "a"*40
        rows = {k: dict(mode="inherit", evidence="old", source="downstream.md", scope="app")
                for k in ("DS-01", "DS-02")}
        rows["RT-03"] = dict(rows["DS-01"], source="runtime-safety.md", mode="exception",
                             approval="approved", reviewed=revision, expires="2030-01-01", reason="legacy",
                             exit="api", protection="isolate")
        old = dict(revision=revision, lock_sha256="c"*64, bin="app", rules=rows)
        new = copy.deepcopy(old)
        new["rules"]["RT-03"] = dict(rows["DS-01"], source="runtime-safety.md")
        with self.assertRaisesRegex(ValueError, "closure"):
            delivery.upgrade(old, new)
        new["rules"]["RT-03"]["evidence"] = "verified"
        delivery.upgrade(old, new)

    def test_wrong_layer(self):
        from scripts.assurance import layers
        with self.assertRaises(ValueError):
            layers({"crates/a": ["crates/b"], "crates/b": ["chips/c"], "chips/c": []})

    def test_workflow(self):
        from scripts.assurance import workflow
        source = (ROOT / ".github/workflows/check.yml").read_text()
        workflow(source)
        for condition in ("if: false", "continue-on-error: true", "shell: echo {0}"):
            with self.assertRaises(ValueError):
                workflow(source.replace("run: make callback-miri", condition+"\n        run: make callback-miri"))

    def test_joint(self):
        events = "start ready open:A dma:A timeout:A idle:A release:A stop:A stopping off".split()
        self.assertEqual(contract_review.joint(events)["released"], 1)
        with self.assertRaises(ValueError):
            contract_review.joint(events[:5]+["complete:A"]+events[5:])

    def test_layout_rejects_stack_and_ram_overlap(self):
        from devices.scripts.firmware_budget import layout, ORIGIN
        from unittest.mock import Mock

        class Section(dict):
            def __init__(self, name, offset, length):
                super().__init__(sh_flags=3, sh_addr=0x20000000 + offset, sh_size=length,
                                 sh_type="SHT_NOBITS" if name == ".bss" else "SHT_PROGBITS", sh_offset=0)
                self.name = name

        elf = Mock()
        origin = ORIGIN["mh1902t"]
        data = Section(".data", 0, 16)
        bss = Section(".bss", 16, 32)
        elf.iter_sections.return_value = [data, bss]
        class Segment(dict):
            def data(self):
                return bytes(self["p_filesz"])

        segment = Segment(p_type="PT_LOAD", p_paddr=origin, p_filesz=16, p_offset=0,
                          p_vaddr=0x20000000, p_memsz=48)
        elf.iter_segments.return_value = [segment]
        syms = {name: dict(st_value=0x20000000+at, st_size=16)
                for name, at in (("__stack_bottom", 48), ("__stack_top", 64), ("a", 16), ("b", 32))}
        args = (elf, "mh1902t", origin, syms, ["a", "b"])
        layout(*args)
        for field, delta in (("p_memsz", 1), ("p_filesz", -1), ("p_offset", 1)):
            segment[field] += delta
            with self.assertRaises(ValueError):
                layout(*args)
            segment[field] -= delta
        data["sh_size"] += 1
        with self.assertRaises(ValueError):
            layout(*args)
        data["sh_size"] -= 1
        for name in (".freertos_stacks", ".diagnostics"):
            section = Section(name, 64, 8)
            section.update(sh_flags=1, sh_type="SHT_NOBITS")
            elf.iter_sections.return_value = [data, bss, section]
            with self.assertRaises(ValueError):
                layout(*args)
        elf.iter_sections.return_value = [data, bss]
        segment.update(p_vaddr=origin, p_memsz=16)
        with self.assertRaises(ValueError):
            layout(*args)
        segment.update(p_vaddr=0x20000000, p_memsz=48)
        syms["b"]["st_value"] -= 1
        with self.assertRaises(ValueError):
            layout(*args)

    def test_device_edges(self):
        from scripts.assurance import layers, device_graph
        layers({"boards/a": ["chips/b"], "chips/b": ["crates/c"], "crates/c": []})
        for src, dst in [("chips/a", "boards/b"), ("boards/b", "firmware/c"),
                         ("crates/a", "boards/b"), ("crates/a", "chips/c")]:
            with self.assertRaises(ValueError):
                layers({src: [dst], dst: []})
        pkg = dict(name="a", manifest_path=str(ROOT / "devices/crates/a/Cargo.toml"),
                   dependencies=[], features={"default": ["run"], "run": ["dep:freertos"]})
        with self.assertRaises(ValueError):
            device_graph([pkg])

    def test_default_drift(self):
        from scripts.assurance import defaults, PORTABLE
        packages = [dict(name=name, features={}) for name in PORTABLE]
        with self.assertRaises(ValueError):
            defaults(packages)
        ui = next(p for p in packages if p["name"] == "moteframe-ui")
        ui["features"]["default"] = ["refresh", "layout", "damage"]
        defaults(packages)
        ui["features"]["default"].append("extra")
        with self.assertRaises(ValueError):
            defaults(packages)

    def test_actual_execution(self):
        from scripts.assurance import JOBS, fields, receipts
        from unittest.mock import patch
        import os
        with patch.dict(os.environ, clear=True):
            for job in JOBS:
                args = [f"{key}={status}" for key, _, status in fields(job)]
                receipts(job, args)
                for i in range(len(args)):
                    for replace in ([], ["skipped"], [args[i], args[i]]):
                        with self.assertRaises(ValueError):
                            receipts(job, args[:i]+replace+args[i+1:])

    def test_lifecycle(self):
        joint = contract_review.joint
        trace = json.loads((ROOT / "scripts/probes/joint-example.json").read_text())
        self.assertEqual(joint(trace), dict(blocked=1, rejected=3, dispatched=2, ignored=1,
                                            overflow=1, recovered=1, released=2, stopped=2))
        for event, change in [
            ("ready", ["ready", "start"]), ("rejected:init", ["post:i"]),
            ("rejected:z", ["rejected:x"]), ("rejected:z", ["rejected:z", "rejected:z"]),
            ("rejected:z", ["post:z"]), ("dispatch:x", ["dispatch:y"]),
            ("done:x", ["dispatch:y", "done:x"]), ("done:x", ["done:x", "arm", "sleep"]),
            ("timeout:A", ["timeout:B"]), ("release:A", []), ("idle:A", []),
            ("ignored:A", ["complete:A"]), ("complete:B", ["complete:B", "complete:B"]),
            ("idle:B", ["idle:A"]), ("stop:A", []), ("rejected:late", ["post:late"]),
            ("rejected:late", ["ready"]), ("restored", ["open:C", "restored"]),
        ]:
            i = trace.index(event)
            with self.subTest(event=event), self.assertRaises(ValueError):
                joint(trace[:i]+change+trace[i+1:])
        self.assertEqual(joint("start ready open:A dma:A stop:A idle:A release:A stopping off".split())["released"], 1)

    def test_frozen_real_product(self):
        from scripts import check_product
        import tempfile
        import subprocess
        example = ROOT / "examples/external-services"
        with tempfile.TemporaryDirectory() as tmp:
            product = Path(tmp) / "product"
            check_product.prepare(product, example, example / "Cargo.lock", "../../devices/crates/moteframe-services",
                                  ROOT / "devices/crates/moteframe-services")
            manifest = product / "Cargo.toml"
            with manifest.open("a") as stream:
                stream.write('\n[[bin]]\nname="external-services"\npath="src/main.rs"\nrequired-features=["full"]\n')
            features = ["diagnostics", "logging", "resources"]
            record = dict(bin="external-services", revision=subprocess.check_output(
                ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(), profile=dict(
                    target="thumbv8m.main-none-eabi", features=["full"], framework={"moteframe-services": features}))
            delivery.resolved(record, manifest)
            features.pop()
            with self.assertRaises(ValueError):
                delivery.resolved(record, manifest)
            features.append("resources")
            record["profile"]["features"] = []
            with self.assertRaises(ValueError):
                delivery.resolved(record, manifest)
            record["profile"]["features"] = ["full"]
            manifest.write_text(manifest.read_text().replace("[dependencies]", "[dev-dependencies]")
                                .replace("optional = true, ", "").replace('["dep:moteframe-services"]', "[]"))
            with self.assertRaisesRegex(ValueError, "unexpected release"):
                delivery.resolved(record, manifest)

    def test_reviewed_policy_identifiers(self):
        docs = list((ROOT / "docs/standards").glob("*.md"))
        documents = [(path, path.read_text()) for path in docs]
        ids = delivery.policy_map(documents)
        for key in ("MOD-06", "MOD-07", "MOD-08", "RT-08", "DS-04", "RS-06", "RS-07"):
            self.assertIn(key, ids)
        with self.assertRaisesRegex(ValueError, "ambiguous policy"):
            delivery.policy_map(documents + [(Path("duplicate.md"), "**MOD-06 duplicate**")])

    def test_rollback_requires_new_evidence(self):
        rules = {k: dict(mode="inherit", evidence="original", source="downstream.md", scope="app")
                 for k in ("DS-01", "DS-02")}
        old = dict(revision="a"*40, lock_sha256="c"*64, bin="demo", rules=rules)
        new = copy.deepcopy(old)
        with self.assertRaisesRegex(ValueError, "fresh"):
            delivery.check_rollback(old, new)
        new["rules"]["DS-02"]["evidence"] = "repeated"
        delivery.check_rollback(old, new)
        new["lock_sha256"] = "b"*64
        with self.assertRaisesRegex(ValueError, "target"):
            delivery.check_rollback(old, new)

    def test_no_product_overrides_or_host_macros(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            config = Path(tmp) / ".cargo"
            config.mkdir()
            (config / "config.toml").write_text('paths = ["other"]')
            with self.assertRaisesRegex(ValueError, "configuration"):
                delivery.check_config(Path(tmp) / "product")
        pkgs = {k: {"targets": [{"kind": [k]}]} for k in ("proc-macro", "lib")}
        deps = [dict(pkg=k, dep_kinds=[dict(kind=None)]) for k in pkgs]
        self.assertEqual(list(delivery.normal_dependencies(dict(deps=deps), pkgs)), ["lib"])

    def test_no_implicit_kernel(self):
        from scripts.assurance import device_graph
        board = dict(name="a", manifest_path=str(ROOT / "devices/boards/a/Cargo.toml"),
                     dependencies=[dict(name="c", rename="alias", path=str(ROOT / "devices/chips/c"),
                                        kind=None, features=[])], features={"default": ["alias/runtime"]})
        chip = dict(name="c", manifest_path=str(ROOT / "devices/chips/c/Cargo.toml"),
                    dependencies=[], features={"runtime": []})
        self.assertEqual(device_graph([board, chip]), 2)
        chip["features"]["runtime"] = ["freertos"]
        with self.assertRaises(ValueError):
            device_graph([board, chip])

    def test_no_substitute_commands(self):
        from scripts.assurance import workflow
        text = (ROOT / ".github/workflows/check.yml").read_text()
        for old, new in [("make guide-tests", "echo make guide-tests"),
                         ("make supply-chain", "make supply-chain || true"),
                         ("make external-product", "# skipped"), ("make firmware-summary", "echo"),
                         ("steps.miri.outcome", "steps.setup.outcome")]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                workflow(text.replace(old, new))

    def test_segment_tail_without_collision(self):
        from devices.scripts.firmware_budget import coverage, region
        coverage((16, 48, 16), [(16, 16, True), (48, 16, False)])
        for span in [(16, 49, 16), (16, 48, 17), (0, 64, 32)]:
            with self.assertRaises(ValueError):
                coverage(span, [(16, 16, True), (48, 16, False)])
        self.assertEqual(region(0, 64, [(0, 16), (80, 16)], [(64, 128, 0)]),
                         dict(free=32, largest_gap=32))
        self.assertEqual(region(0, 64, [(0, 16), (32, 16)]), dict(free=32, largest_gap=16))
        for bad in [[(0, 16), (72, 16)], [(60, 12)], [(129, 1)]]:
            with self.assertRaises(ValueError):
                region(0, 64, bad, [(64, 128, 0)])

    def test_indirect_dependencies(self):
        from scripts import assurance as gate
        for flag in ("free-rtos", "Free_RTOS", "freertos", "free.rtos"):
            pkg = dict(name="a", manifest_path=str(ROOT / "devices/crates/a/Cargo.toml"),
                       dependencies=[dict(name="other", features=[flag], kind=None)], features={})
            with self.assertRaises(ValueError):
                gate.device_graph([pkg])
            with self.assertRaisesRegex(ValueError, "root -> indirect -> vendor"):
                gate.target_tree("0root v1|\n1indirect v1|\n2vendor v1|" + flag)
        members = dict(gate.MEMBERS)
        members["replacement"] = members.pop("fr8029d-chip")
        with self.assertRaises(ValueError):
            gate.membership(members)
        with self.assertRaises(ValueError):
            gate.target_tree("0moteframe-ui v1|damage,default,layout,refresh,frame-pacing",
                             {"moteframe-ui": {"damage", "default", "layout", "refresh"}})

    def test_mandatory_subcommands(self):
        from scripts.assurance import workflow
        source = (ROOT / ".github/workflows/check.yml").read_text()
        for key in ("BLE_OTA_FAULTS", "--self-test-finish-retry", "run: make secrets",
                    "scripts.tests.test_skills", "BLE_PERIPHERAL_TESTS", "--self-test-fr26"):
            line, = [s for s in source.splitlines(True) if key in s]
            for replacement in ("", line + line, line.rstrip()+" || true\n"):
                with self.subTest(key=key), self.assertRaises(ValueError):
                    workflow(source.replace(line, replacement))

    def test_examples_are_not_policies(self):
        with self.assertRaises(ValueError):
            delivery.policy_map([(Path("r.md"), "text `a\n**RT-99 sample**\nb` end")])
        for wrapper in ("~~~txt\n%s\n~~~", "```\n%s\n```", "<!--\n%s\n-->"):
            text = "**RT-01 Must**\n" + wrapper % "**RT-99 fake**"
            self.assertEqual(delivery.policy_map([(Path("r.md"), text)]), {"RT-01": "r.md"})

    def test_stop_intake_before_drain(self):
        events = ("start ready post:x open:A dma:A stopping rejected:y dispatch:x done:x "
                  "cancel:A idle:A release:A stop:A off").split()
        self.assertEqual(contract_review.joint(events)["rejected"], 1)
        for change in ("post:y", "open:B", "stopping", "arm", "dma:B"):
            with self.assertRaises(ValueError):
                contract_review.joint([change if s == "rejected:y" else s for s in events])

    def test_deadlines(self):
        for tick, result in [(0, "complete"), (1, "timeout"), (2, "timeout")]:
            events = ["start", "ready", "open:A", "dma:A", result+":A", "take:A",
                      "idle:A", "release:A", "stop:A", "stopping", "off"]
            trace = dict(events=events, clock={"A": dict(start=4294967294, wait=3, at=tick,
                                                        signals=["cancel", "complete"])})
            self.assertEqual(contract_review.joint(trace)["taken"], 1)
            for replacement in ([], ["take:A", "take:A"], ["take:B"]):
                with self.assertRaises(ValueError):
                    contract_review.joint(dict(trace, events=events[:5]+replacement+events[6:]))
            for wrong in {"timeout", "complete", "cancel"} - {result}:
                with self.assertRaises(ValueError):
                    contract_review.joint(dict(trace, events=events[:4]+[wrong+":A"]+events[5:]))
            for at in (4294967293, -1, True, 4294967296):
                trace["clock"]["A"]["at"] = at
                with self.assertRaises(ValueError):
                    contract_review.joint(trace)

    def test_product_change_renews_evidence(self):
        rules = {k: dict(mode="inherit", evidence="old", source="downstream.md", scope="app")
                 for k in ("DS-01", "DS-02")}
        old = dict(revision="a"*40, lock_sha256="c"*64, bin="demo", rules=rules,
                   profile=dict(target="thumbv7m-none-eabi", features=[], framework={"moteframe-core": []}),
                   artifact=dict(product_revision="d"*40, source="src/main.rs", runtime="bare",
                                 elf_sha256="b"*64, flash=256, static_ram=16, msp=128, tasks=0))
        delivery.validate_record(old)
        for field, value in (("product_revision", "e"*40), ("source", "src/other.rs"),
                             ("elf_sha256", "f"*64), ("flash", 255)):
            new = copy.deepcopy(old)
            new["artifact"][field] = value
            with self.assertRaisesRegex(ValueError, "refresh"):
                delivery.upgrade(old, new)
            new["rules"]["DS-02"]["evidence"] = "rerun"
            delivery.upgrade(old, new)
            with self.assertRaises(ValueError):
                delivery.check_rollback(old, new)
        new.pop("artifact")
        with self.assertRaises(ValueError):
            delivery.upgrade(old, new)

    def test_elf_identity_and_measurement(self):
        import tempfile
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "product.elf"
            path.write_bytes(b"first")
            metrics = dict(flash=200, static_ram=10, msp=20, tasks=0)
            row = dict(metrics, elf_sha256=delivery.digest(path.read_bytes()))
            record = dict(bin="app", artifact=dict(row))
            budget = path.with_suffix(".json")
            budget.write_text(json.dumps(dict(app=dict(limit=metrics, baseline=metrics,
                growth=dict.fromkeys(metrics, 0), minimum=dict(msp=20, tasks=0)))))
            with patch.object(delivery, "linked_bytes", return_value=row):
                delivery.check_artifact(record, path, budget)
                record["artifact"]["flash"] -= 1
                with self.assertRaisesRegex(ValueError, "metrics"):
                    delivery.check_artifact(record, path, budget)
                path.write_bytes(b"other")
                with self.assertRaisesRegex(ValueError, "wrong product ELF"):
                    delivery.check_artifact(record, path, budget)

    def test_timed_teardown(self):
        events = ("start ready open:A dma:A stopping cancel:A take:A idle:A "
                  "ignored:A release:A stop:A off").split()
        record = dict(start=3, wait=3, at=5, signals=["cancel"])
        trace = dict(events=events, clock={"A": record})
        self.assertEqual(contract_review.joint(trace)["ignored"], 1)
        for field, value in (("wait", 0), ("wait", 2**31), ("signals", ["cancel", "cancel"]),
                             ("signals", []), ("at", 6)):
            with self.assertRaises(ValueError):
                contract_review.joint(dict(trace, clock={"A": dict(record, **{field: value})}))
        with self.assertRaises(ValueError):
            contract_review.joint(dict(trace, clock={"B": record}))

    def test_independent_device_roots(self):
        from scripts.assurance import device_features, target_tree, root_features
        for selection in [(), ("--no-default-features",)]:
            expected = device_features(selection)
            text = "\n".join("0"+k+" v1|"+",".join(v) for k, v in expected.items())
            target_tree(text, expected)
            with self.assertRaises(ValueError):
                target_tree(text+"\n1moteframe-ui v1|frame-pacing,refresh", expected)
        expected = root_features("fr8026d-chip", ())
        text = "0fr8026d-chip v1|default,factory-trim,fr802x-common,jedec\n1fr802x-common v1|factory-trim"
        target_tree(text, expected)
        with self.assertRaises(ValueError):
            target_tree(text+",pwm", expected)

    def test_standalone_steps(self):
        from scripts.assurance import workflow
        source = (ROOT / ".github/workflows/check.yml").read_text()
        with self.assertRaises(ValueError):
            workflow(source.replace("jobs:", "defaults:\n  run:\n    shell: echo {0}\njobs:"))
        for key in ("BLE_OTA_FAULTS", "run: make secrets", "scripts.tests.test_skills"):
            line, = [s for s in source.splitlines(True) if key in s]
            with self.assertRaises(ValueError):
                workflow(source.replace(line, line+"      - name: duplicate\n"+line))

    def test_intake_guards_without_other_faults(self):
        for content in ("stopping open:A stop:A", "open:A stopping dma:A stop:A idle:A release:A",
                        "open:A stop:A stopping arm sleep irq restored ack",
                        "open:A stop:A stopping post:y dispatch:y done:y"):
            with self.assertRaises(ValueError):
                contract_review.joint(("start ready "+content+" off").split())

    def test_chronology_and_unconsumed_result(self):
        def ticket(name):
            return [op+":"+name for op in ("open","dma","complete","idle","take","release","stop")]
        a, b = ticket("A"), ticket("B")
        clock = dict(start=100, wait=10, at=104, signals=["complete"])
        events = ["start", "ready"]+a+b+["stopping", "off"]
        for start, at in ((104,105), (105,106)):
            contract_review.joint(dict(events=events, clock=dict(A=clock, B=dict(clock, start=start, at=at))))
        contract_review.joint(dict(events=events, clock=dict(A=dict(clock, start=2**32-6, at=2**32-2),
                                                             B=dict(clock, start=0, at=2))))
        with self.assertRaises(ValueError):
            contract_review.joint(dict(events=events, clock=dict(A=clock, B=dict(clock, start=101, at=102))))
        events = ["start","ready"]+a[:4]+"arm sleep irq restored ack".split()+a[4:]+["stopping","off"]
        with self.assertRaises(ValueError):
            contract_review.joint(dict(events=events, clock=dict(A=clock)))
