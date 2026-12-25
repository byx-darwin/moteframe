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
