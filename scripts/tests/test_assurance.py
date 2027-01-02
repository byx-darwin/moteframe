"""Counterexamples for delivery checks. No physical devices or external inputs."""
import copy
import json
import sys
from pathlib import Path
import unittest

from scripts import contract_review, delivery, device_evidence as evidence
from scripts.python_cases import fixture_git_env

ROOT = Path(__file__).resolve().parents[2]


def outcomes(check):
    """Simulate the child process streams, including stderr for unittest."""
    from subprocess import CompletedProcess
    out = err = ""
    if check and check[0] is evidence.rust:
        _, cases, *deferred = check
        ignored = deferred[0] if deferred else ()
        out = "".join(f"test {name} ... ok\n" for name in cases)
        out += "".join(f"test {name} ... ignored, requires ARM\n" for name in ignored)
        out += f"test result: ok. {len(cases)} passed; 0 failed; {len(ignored)} ignored; 0 measured; 0 filtered out;\n"
    elif check and check[0] is evidence.python_suite:
        cases = check[1]
        err = "".join(f"{case.split('.')[-1]} ({case}) ... ok\n" for case in cases)
        err += f"Ran {len(cases)} tests in 0.123s\n\nOK\n"
    elif check == (evidence.task_probe,):
        out = (f"freertos-task: load=4760 B static=2392 B MSP=2048 B task stacks=2048 B sha256={'a'*64}\n"
               "PASS freertos-task rollover delay timeout IRQ6 rejected notified\n")
    elif check == (evidence.uart_probe,):
        for runtime, stacks in (("bare", 0), ("freertos", 2048)):
            for index, profile in enumerate(("uart1", "uart2", "dual")):
                digest = str((3 if stacks else 0)+index)*64
                out += (f"uart-irq {runtime} {profile}: load=5800 B static={512+stacks} B MSP=2048 B "
                        f"task stacks={stacks} B sha256={digest}\n"
                        f"PASS uart-irq {runtime} {profile} rx tx masks fault isolated\n")
    elif check == (evidence.qemu,):
        for runtime in ("bare", "freertos"):
            out += f"PASS {runtime} 3, corrupted startup data rejected\n"
            for options in evidence.REPLAY:
                out += (f"sdk-replay{options} {runtime} mh1902t-replay: load=1234 B static=16 B "
                        f"MSP=2048 B task stacks=0 B sha256={'a'*64}\n")
                serial = ", IRQ6 RX/TX" if "uart1" in options.split(",") else ""
                serial += ", IRQ29 RX/TX" if "uart2" in options.split(",") else ""
                out += f"PASS {runtime} reference handoff, IRQ9{serial}, three beats and bad init rejection\n"
    elif check == (evidence.flash,):
        out = "\n".join(evidence.FLASH)
    return CompletedProcess([], 0, out, err)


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

    def test_runtime_is_not_a_device_provider(self):
        from scripts.assurance import device_graph, target_tree
        for name in ("mh1902t-rt", "moteframe-firmware-build", "moteframe-runtime-freertos", "mh1902t-uart-irq"):
            for kind in (None, "build"):
                dep = dict(name=name, rename="renamed", kind=kind, source="registry",
                           optional=True, target='cfg(target_os = "none")', features=[])
                chip = dict(name="chip", manifest_path=str(ROOT / "devices/chips/chip/Cargo.toml"),
                            dependencies=[dep], features={})
                with self.subTest(kind=kind, name=name), self.assertRaisesRegex(ValueError, "runtime dependency"):
                    device_graph([chip])
            with self.assertRaisesRegex(ValueError, "runtime dependency"):
                target_tree(f"0chip v1|\n1helper v1|\n2{name} v0.1.0|")

    def test_runtime_workspace_and_host_edges(self):
        from scripts.assurance import runtime_contracts
        rt = ROOT / "devices/runtimes/mh1902t-rt"
        workspace = dict(name="mh1902t-rt", version="0.1.0", manifest_path=str(rt / "Cargo.toml"),
                         dependencies=[], targets=[dict(kind=["lib"], src_path=str(rt / "src/lib.rs"))], features={})
        mh = ROOT / "devices/firmware/mh1902t-bringup"
        edges = [dict(name="mh1902t-rt", kind=kind, rename=None, path=str(rt), req="=0.1.0",
                      uses_default_features=False, target=None, features=[], optional=False)
                 for kind in (None, "build")]
        name = "moteframe-firmware-build"
        build = rt.parent / "freertos"
        tool = dict(workspace, name=name, manifest_path=str(build / "Cargo.toml"),
                    targets=[dict(kind=["lib"], src_path=str(build / "src/lib.rs"))])
        helper = dict(edges[1], name=name, optional=True, path=str(build))
        runtime = "moteframe-runtime-freertos"
        adapter = rt.parent / "freertos-runtime"
        library = dict(workspace, name=runtime, manifest_path=str(adapter / "Cargo.toml"),
                       targets=[dict(kind=["lib"], src_path=str(adapter / "src/lib.rs"))])
        target = dict(edges[0], name=runtime, optional=True, path=str(adapter))
        irq = "mh1902t-uart-irq"
        uart = rt.parent / irq
        chip = dict(edges[0], name="mh1902t-chip", optional=True, path=str(ROOT / "devices/chips/megahunt/mh1902t"))
        provider = dict(workspace, name=irq, manifest_path=str(uart / "Cargo.toml"), dependencies=[chip],
                        targets=[dict(kind=["lib"], src_path=str(uart / "src/lib.rs"))],
                        features={p: ["dep:mh1902t-chip", "mh1902t-chip/"+p] for p in ("uart1", "uart2")})
        irq_dep = dict(edges[0], name=irq, optional=True, path=str(uart))
        ports = {p: ["mh1902t-chip/"+p, "dep:"+irq, irq+"/"+p] for p in ("uart1", "uart2")}
        fw = dict(name="mh1902t-bringup", manifest_path=str(mh / "Cargo.toml"),
                  dependencies=[*edges, helper, target, irq_dep],
                  features={"default": [], "freertos": ["dep:" + name, "dep:" + runtime], **ports,
                            "uart1-rx-hex": ["uart1"], "uart1-rx-diag": ["uart1-rx-hex"]})
        sample = dict(name="external-mh1902t", manifest_path=str(ROOT / "examples/external-mh1902t/Cargo.toml"),
                      dependencies=[dict(dep, optional=True) for dep in edges])
        packages = [workspace, tool, library, provider]
        runtime_contracts(packages, [fw, sample])
        for bad in ([workspace, tool, library], [workspace, library, provider], [tool, library, provider],
                    [workspace, tool, tool, provider]):
            with self.assertRaises(ValueError):
                runtime_contracts(bad, [fw, sample])
        for deps in ([], [chip, chip], [dict(chip, optional=False)], [dict(chip, kind="build")],
                     [dict(chip, name="other")], [dict(chip, source="registry")],
                     [dict(chip, path=str(mh))], [dict(chip, req="*")], [dict(chip, rename="alias")],
                     [dict(chip, target="cfg(unix)")], [dict(chip, uses_default_features=True)],
                     [dict(chip, features=["uart1"])]):
            with self.subTest(deps=deps), self.assertRaises(ValueError):
                runtime_contracts([*packages[:-1], dict(provider, dependencies=deps)], [fw, sample])
        for change in (dict(uart1=provider["features"]["uart2"]), dict(default=["uart1"]), dict(other=[])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                runtime_contracts([*packages[:-1], dict(provider, features=provider["features"] | change)], [fw, sample])
        for change in (dict(name="other"), dict(manifest_path=str(mh / "Cargo.toml")),
                       dict(dependencies=[dict(name="helper", kind="build")]), dict(features={"default": []}),
                       dict(targets=[dict(kind=["lib"], src_path=str(mh / "src/main.rs"))]),
                       dict(targets=[dict(kind=["lib"]), dict(kind=["custom-build"])])):
            for index in range(len(packages)):
                changed = packages.copy()
                changed[index] = dict(packages[index], **change)
                with self.subTest(change=change, index=index), self.assertRaises(ValueError):
                    runtime_contracts(changed, [fw, sample])
        for change in (dict(req="*"), dict(rename="alias"), dict(target="cfg(unix)"),
                       dict(source="registry"), dict(uses_default_features=True),
                       dict(path=str(mh)), dict(features=["extra"]), dict(kind="dev")):
            for index in range(len(fw["dependencies"])):
                deps = fw["dependencies"].copy()
                deps[index] = dict(deps[index], **change)
                with self.subTest(change=change, index=index), self.assertRaises(ValueError):
                    runtime_contracts(packages, [dict(fw, dependencies=deps), sample])
        for change in (dict(freertos=[]), dict(freertos=["dep:" + name]), dict(freertos=["dep:" + runtime]),
                       dict(default=["freertos"]), dict(logging=["dep:" + name]), dict(uart1=["dep:" + runtime]),
                       dict(uart1=ports["uart2"]), dict(uart2=["mh1902t-chip/uart2"]), dict(spi=["dep:"+irq]),
                       dict(logging=["uart1"]), dict(freertos=["dep:"+name, "dep:"+runtime, "dep:"+irq])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                runtime_contracts(packages, [dict(fw, features=fw["features"] | change), sample])
        for changed in ([fw], [sample], [fw, dict(sample, dependencies=edges)], [dict(fw, dependencies=edges), sample],
                        [dict(fw, dependencies=[*edges, helper, irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, target, irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, helper, target]), sample],
                        [dict(fw, dependencies=[*edges, dict(helper, optional=False), target, irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, helper, dict(target, optional=False), irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, helper, target, dict(irq_dep, optional=False)]), sample],
                        [dict(fw, dependencies=[*edges, dict(helper, kind=None), target, irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, helper, dict(target, kind="build"), irq_dep]), sample],
                        [dict(fw, dependencies=[*edges, helper, target, dict(irq_dep, kind="build")]), sample],
                        [dict(fw, dependencies=[*fw["dependencies"], helper]), sample],
                        [fw, dict(sample, dependencies=[*sample["dependencies"], irq_dep])],
                        [fw, dict(sample, dependencies=[*sample["dependencies"], target])],
                        [fw, dict(sample, dependencies=[*sample["dependencies"], helper])],
                        [dict(fw, dependencies=[edges[0], helper]), sample], [fw, sample, dict(fw, name="fr8029d-bringup")]):
            with self.assertRaises(ValueError):
                runtime_contracts(packages, changed)

    def test_transitive_runtime_owners(self):
        from scripts.assurance import runtime_consumers
        # A secondary workspace member can activate an optional helper on just one target.
        names = ["fr8029dp-bringup", "fr8029dp-product-link", "adapter", "mh1902t-rt"]
        packages = [dict(id=n, name=n) for n in names]
        nodes = [dict(id=n, deps=[]) for n in names]
        meta = dict(packages=packages, workspace_members=names[:2], resolve=dict(nodes=nodes))
        nodes[1]["deps"] = [dict(pkg=names[2], name="helper",
                                dep_kinds=[dict(kind="build", target='cfg(target_os = "none")')])]
        edge = dict(pkg=names[3], name="alias", dep_kinds=[dict(kind="dev")])
        nodes[2]["deps"] = [edge]
        self.assertCountEqual([p["name"] for p in runtime_consumers(meta)], names[:2])
        for name in ("mh1902t-rt", "moteframe-firmware-build", "moteframe-runtime-freertos", "mh1902t-uart-irq"):
            packages[-1]["name"] = name
            for kind in (None, "build"):
                edge["dep_kinds"] = [dict(kind="dev"), dict(kind=kind)]
                with self.subTest(kind=kind, name=name), self.assertRaisesRegex(ValueError, "indirect runtime"):
                    runtime_consumers(meta)

    def test_build_helper_is_activated_only_for_freertos(self):
        from scripts.assurance import mh_tree
        template = f"1mh1902t-rt v0.1.0 ({ROOT}/devices/runtimes/mh1902t-rt)|"
        helper = f"1moteframe-firmware-build v0.1.0 ({ROOT}/devices/runtimes/freertos)|"
        chip = f"1mh1902t-chip v0.1.0 ({ROOT}/devices/chips/megahunt/mh1902t)|default"
        runtime = f"1moteframe-runtime-freertos v0.1.0 ({ROOT}/devices/runtimes/freertos-runtime)|"
        for rtos in (False, True):
            flags = "default," + ("freertos," if rtos else "") + "sdk-reference"
            header = f"0mh1902t-bringup v0.1.0 ({ROOT}/devices/firmware/mh1902t-bringup)|{flags}"
            for kind, base, dep, wrong in (("build", [header, template], helper, runtime),
                                           ("normal", [header, chip, template], runtime, helper)):
                lines = base + ([dep] if rtos else [])
                mh_tree("\n".join(lines), rtos, kind)
                for bad in (lines + [dep], lines[:-1], base + [wrong], lines + ["2other v1|"]):
                    with self.subTest(rtos=rtos, kind=kind, bad=bad), self.assertRaises(ValueError):
                        mh_tree("\n".join(bad), rtos, kind)

    def test_uart_provider_and_firmware_graphs(self):
        from scripts.assurance import mh_tree, uart_tree
        irq = f"mh1902t-uart-irq v0.1.0 ({ROOT}/devices/runtimes/mh1902t-uart-irq)|"
        chip = f"mh1902t-chip v0.1.0 ({ROOT}/devices/chips/megahunt/mh1902t)|"
        rt = f"1mh1902t-rt v0.1.0 ({ROOT}/devices/runtimes/mh1902t-rt)|"
        for ports in ((), ("uart1",), ("uart2",), ("uart1", "uart2")):
            flags = ",".join(ports)
            provider = ["0"+irq+flags] + (["1"+chip+flags] if ports else [])
            uart_tree("\n".join(provider), ports)
            for bad in (provider[:-1], provider+["1"+chip+flags], [*provider[:-1], provider[-1]+"default"]):
                with self.subTest(ports=ports, bad=bad), self.assertRaises(ValueError):
                    uart_tree("\n".join(bad), ports)
            for rtos in (False, True):
                root = "default," + ("freertos," if rtos else "") + "sdk-reference"
                suffix = ","+flags if ports else ""
                header = f"0mh1902t-bringup v0.1.0 ({ROOT}/devices/firmware/mh1902t-bringup)|{root}{suffix}"
                normal = [header, "1"+chip+"default"+suffix, rt]
                if ports:
                    normal.extend(["1"+irq+flags, "2"+chip+"default"+suffix])
                build = [header, rt]
                if rtos:
                    normal.append(f"1moteframe-runtime-freertos v0.1.0 ({ROOT}/devices/runtimes/freertos-runtime)|")
                    build.append(f"1moteframe-firmware-build v0.1.0 ({ROOT}/devices/runtimes/freertos)|")
                for kind, lines in (("normal", normal), ("build", build)):
                    mh_tree("\n".join(lines), rtos, kind, ports)
                    for bad in (lines+["1"+irq+flags], [s for s in lines if not s.startswith("2")],
                                [s.replace("uart1", "uart2") for s in lines], lines+["1"+chip+"default"]):
                        if bad != lines:
                            with self.subTest(kind=kind, ports=ports, bad=bad), self.assertRaises(ValueError):
                                mh_tree("\n".join(bad), rtos, kind, ports)

    def test_uart_provider_in_release_declarations(self):
        from unittest.mock import patch
        manifest = ROOT / "devices/firmware/mh1902t-bringup/Cargo.toml"
        irq, ports = "mh1902t-uart-irq", ["uart1", "uart2"]
        packages = {"mh1902t-chip": ["default", *ports], "mh1902t-rt": [], irq: ports}
        record = dict(bin="mh1902t-reference", revision=delivery.git_output(ROOT, "rev-parse", "HEAD").strip(),
                      profile=dict(target="thumbv7m-none-eabi", features=["sdk-reference", *ports], framework=packages))
        delivery.resolved(record, manifest)
        packages[irq] = ["uart1"]
        with self.assertRaisesRegex(ValueError, "unexpected release dependencies"):
            delivery.resolved(record, manifest)
        del packages[irq]
        providers = delivery.framework_providers(ROOT)
        del providers[irq]
        with patch.object(delivery, "framework_providers", return_value=providers), \
                self.assertRaisesRegex(ValueError, "selected runtime unavailable"):
            delivery.resolved(record, manifest)

    def test_freertos_provider_in_release_declarations(self):
        from unittest.mock import patch
        manifest = ROOT / "devices/firmware/mh1902t-bringup/Cargo.toml"
        runtime = "moteframe-runtime-freertos"
        packages = {"mh1902t-chip": ["default"], "mh1902t-rt": [], runtime: []}
        record = dict(bin="mh1902t-reference", revision=delivery.git_output(ROOT, "rev-parse", "HEAD").strip(),
                      profile=dict(target="thumbv7m-none-eabi", features=["freertos", "sdk-reference"], framework=packages))
        delivery.resolved(record, manifest)
        del packages[runtime]
        with self.assertRaisesRegex(ValueError, "unexpected release dependencies"):
            delivery.resolved(record, manifest)
        providers = delivery.framework_providers(ROOT)
        del providers[runtime]
        with patch.object(delivery, "framework_providers", return_value=providers), \
                self.assertRaisesRegex(ValueError, "selected runtime unavailable"):
            delivery.resolved(record, manifest)

    def test_mh_runtime_in_release_declarations(self):
        from unittest.mock import patch
        manifest = ROOT / "examples/external-mh1902t/Cargo.toml"
        features = ["uart1", "uart2"]
        packages = {"mh1902t-chip": features, "mh1902t-rt": []}
        record = dict(bin="external-mh1902t-startup", revision=delivery.git_output(ROOT, "rev-parse", "HEAD").strip(),
                      profile=dict(target="thumbv7m-none-eabi", features=["startup", *features], framework=packages))
        delivery.resolved(record, manifest)
        providers = delivery.framework_providers(ROOT)
        providers["mh1902t-rt"] = manifest
        with patch.object(delivery, "framework_providers", return_value=providers), \
                self.assertRaisesRegex(ValueError, "unexpected local framework"):
            delivery.resolved(record, manifest)
        del packages["mh1902t-rt"]
        with self.assertRaisesRegex(ValueError, "unexpected release dependencies"):
            delivery.resolved(record, manifest)
        del providers["mh1902t-rt"]
        with patch.object(delivery, "framework_providers", return_value=providers), \
                self.assertRaisesRegex(ValueError, "selected runtime unavailable"):
            delivery.resolved(record, manifest)

    def test_pre_runtime_framework_providers(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for folder, name in ((root, "base"), (root / "devices", "board")):
                (folder / "src").mkdir(parents=True)
                (folder / "src/lib.rs").write_text("")
                (folder / "Cargo.toml").write_text(
                    f'[workspace]\n[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n')
            self.assertEqual(set(delivery.framework_providers(root)), {"base", "board"})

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
                                            overflow=1, recovered=1, released=2, stopped=2,
                                            reasons=dict(not_ready=1, full=1, stopping=1, sleeping=0)))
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
        example = ROOT / "examples/external-services"
        with tempfile.TemporaryDirectory() as tmp:
            product = Path(tmp) / "product"
            check_product.prepare(product, example, example / "Cargo.lock", "../../devices/crates/moteframe-services",
                                  ROOT / "devices/crates/moteframe-services")
            manifest = product / "Cargo.toml"
            with manifest.open("a") as stream:
                stream.write('\n[[bin]]\nname="external-services"\npath="src/main.rs"\nrequired-features=["full"]\n')
            features = ["diagnostics", "logging", "resources"]
            record = dict(bin="external-services", revision=delivery.git_output(
                ROOT, "rev-parse", "HEAD").strip(), profile=dict(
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
            delivery.check_rollback(old, new, previous=old)
        new["rules"]["DS-02"]["evidence"] = "repeated"
        delivery.check_rollback(old, new, previous=old)
        new["lock_sha256"] = "b"*64
        with self.assertRaisesRegex(ValueError, "target"):
            delivery.check_rollback(old, new, previous=old)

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
                    "scripts.python_cases reviewed", "BLE_PERIPHERAL_TESTS", "--self-test-fr26"):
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
                                 chip="demo", board="evb", budget_sha256="0"*64,
                                 elf_sha256="b"*64, flash=256, static_ram=16, msp=128, tasks=0))
        delivery.validate_record(old)
        for field, value in (("product_revision", "e"*40), ("source", "src/other.rs"),
                             ("elf_sha256", "f"*64), ("flash", 255), ("budget_sha256", "e"*64),
                             ("board", "rev2"), ("chip", "other")):
            new = copy.deepcopy(old)
            new["artifact"][field] = value
            with self.assertRaisesRegex(ValueError, "refresh"):
                delivery.upgrade(old, new)
            new["rules"]["DS-02"]["evidence"] = "rerun"
            delivery.upgrade(old, new)
            with self.assertRaises(ValueError):
                delivery.check_rollback(old, new, previous=old)
        new.pop("artifact")
        with self.assertRaises(ValueError):
            delivery.upgrade(old, new)

    def test_image_target_requires_all_four_properties(self):
        import subprocess
        from unittest.mock import patch
        required = ['target_arch="arm"', 'target_pointer_width="32"', 'target_endian="little"', 'target_os="none"']
        with patch.object(delivery.subprocess, "check_output") as query:
            for missing in required:
                query.return_value = "\n".join(line for line in required if line != missing)
                with self.subTest(missing=missing), self.assertRaises(ValueError):
                    delivery.check_image_target("thumbv7m-none-eabi")
            query.side_effect = subprocess.TimeoutExpired("rustc", 30)
            with self.assertRaises(ValueError):
                delivery.check_image_target("thumbv7m-none-eabi")

    def test_elf_identity_and_measurement(self):
        import tempfile
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "product.elf"
            path.write_bytes(b"first")
            metrics = dict(flash=200, static_ram=10, msp=20, tasks=0)
            row = dict(metrics, elf_sha256=delivery.digest(path.read_bytes()))
            record = dict(bin="app", artifact=dict(row, runtime="bare", source="src/main.rs",
                                                   board="evb", chip="demo"),
                          profile=dict(target="thumbv7m-none-eabi", features=[], framework={"core": []}))
            budget = path.with_suffix(".json")
            budget.write_text(json.dumps(dict(app=dict(limit=metrics, baseline=metrics,
                inventory=dict(runtime="bare", source="src/main.rs", task_symbols=[], chip="demo",
                               board="evb", **record["profile"]),
                growth=dict.fromkeys(metrics, 0), minimum=dict(msp=20, tasks=0)))))
            record["artifact"]["budget_sha256"] = delivery.digest(budget.read_bytes())
            with patch.object(delivery, "linked_bytes", return_value=row):
                delivery.check_artifact(record, path, budget)
                # A matching, independently hashed inventory must not authorize a foreign ELF.
                for target in ("riscv32imac-unknown-none-elf", "x86_64-unknown-linux-gnu",
                               "armv7-unknown-linux-gnueabihf", "armebv7r-none-eabi"):
                    wrong = copy.deepcopy(record)
                    wrong["profile"]["target"] = target
                    policy = json.loads(budget.read_bytes())
                    policy["app"]["inventory"]["target"] = target
                    other = path.with_suffix(".other.json")
                    other.write_text(json.dumps(policy))
                    wrong["artifact"]["budget_sha256"] = delivery.digest(other.read_bytes())
                    with self.subTest(target=target), self.assertRaisesRegex(ValueError, "target incompatible"):
                        delivery.check_artifact(wrong, path, other)
                changed = json.loads(budget.read_bytes())
                changed["app"]["limit"]["flash"] += 1
                original = budget.read_bytes()
                budget.write_text(json.dumps(changed))
                with self.assertRaisesRegex(ValueError, "digest"):
                    delivery.check_artifact(record, path, budget)
                budget.write_bytes(original)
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
        for key in ("BLE_OTA_FAULTS", "run: make secrets", "scripts.python_cases reviewed"):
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

    def test_returning_exception(self):
        rows = {k: dict(mode="inherit", evidence="initial", source="downstream.md", scope="app")
                for k in ("DS-01", "DS-02")}
        original = dict(revision="a"*40, lock_sha256="c"*64, bin="app", rules=rows)
        previous = copy.deepcopy(original)
        previous["revision"] = "b"*40
        previous["rules"]["DS-02"]["evidence"] = "middle"
        rows["DS-01"].update(mode="exception", approval="first", reviewed=original["revision"],
                             reason="compat", expires="2099-01-01", exit="next", protection="guard")
        previous["rules"]["DS-01"]["evidence"] = "closed"
        delivery.upgrade(original, previous)
        current = copy.deepcopy(original)
        current["rules"]["DS-02"]["evidence"] = "repeat"
        for changes in ({}, {"approval": "second"}, {"evidence": "rerun"}):
            bad = copy.deepcopy(current)
            bad["rules"]["DS-01"].update(changes)
            delivery.upgrade(previous, bad)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                delivery.check_rollback(original, bad, previous=previous)
        current["rules"]["DS-01"].update(approval="second", evidence="rerun")
        delivery.check_rollback(original, current, previous=previous)

    def test_private_budget_inventory(self):
        inventory = dict(runtime="freertos", task_symbols=["heartbeat", "idle"],
                         source="src/main.rs", target="thumbv7m-none-eabi")
        profile = dict(target=inventory["target"], features=["full"], framework={"core": ["log"]})
        inventory.update(board="evb", chip="demo", **profile)
        record = dict(bin="app", profile=profile,
                      artifact={k: v for k, v in inventory.items() if k not in profile})
        for changes in (dict(runtime="bare", task_symbols=[]), dict(task_symbols=["idle"]),
                        dict(task_symbols=["idle", "unrelated"]), dict(target="thumbv8m.main-none-eabi"),
                        dict(source="src/other.rs"), {}, dict(runtime="bare")):
            policy = {"app": {"inventory": dict(inventory, **changes) if changes else {}}}
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                delivery.product_limits(record, policy)
        with self.assertRaises(ValueError):
            delivery.product_limits(record, {"app": {}})
        policy = {"app": {"inventory": inventory, "limit": 123}}
        self.assertEqual(delivery.product_limits(record, policy), {"app": {"limit": 123}})
        self.assertIn("inventory", policy["app"])
        for key, value in (("board", "other"), ("chip", "other"), ("features", []), ("framework", {"core": []})):
            bad = copy.deepcopy(policy)
            bad["app"]["inventory"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                delivery.product_limits(record, bad)


    def test_required_device_groups(self):
        from scripts.assurance import workflow, fields
        import re
        text = (ROOT / ".github/workflows/check.yml").read_text()
        for group in ("admission", "roles", "handoff", "mh1902t", "recovery"):
            with self.subTest(group=group):
                self.assertIn((group+".checked", "steps."+group+".outputs.checked", "passed"),
                              list(fields("device-regression")))
                block, = re.findall(r"(?m)^      - name: [^\n]+\n        id: "+group+r"\n(?:        [^\n]*\n)+", text)
                for change in ("", block+block, block.replace("run: ", "run: echo "),
                               block.replace("run: ", "if: false\n        run: ")):
                    with self.assertRaises(ValueError):
                        workflow(text.replace(block, change))

    def test_device_receipt_only_after_last_command(self):
        import subprocess
        from unittest.mock import patch
        from scripts import assurance
        for name, count in {"admission": 4, "roles": 5, "handoff": 11, "mh1902t": 17, "recovery": 2}.items():
            with self.subTest(group=name), patch.object(assurance, "receipt") as emit, \
                    patch.object(assurance.subprocess, "run") as run, patch("builtins.print"):
                valid = list(map(outcomes, evidence.CHECKS[name]))
                self.assertEqual(len(valid), count)
                run.side_effect = valid[:-1]+[subprocess.CalledProcessError(1, "failed")]
                with self.assertRaises(subprocess.CalledProcessError):
                    assurance.device_group(name)
                emit.assert_not_called()
                run.reset_mock(side_effect=True)
                run.side_effect = valid
                assurance.device_group(name)
                self.assertEqual(run.call_count, count)
                self.assertTrue(all(c.kwargs["check"] for c in run.call_args_list))
                emit.assert_called_once_with("checked")

    def test_queue_without_hardware(self):
        for body, count in [("", 0), ("post:x dispatch:x done:x", 1)]:
            report = contract_review.joint(("start ready "+body+" stopping off").split())
            self.assertEqual((report["stopped"], report["dispatched"]), (0, count))
        trace = "start ready post:x stopping rejected:y dispatch:x done:x off"
        self.assertEqual(contract_review.joint(trace.split())["rejected"], 1)
        for body in ("post:x", "post:x dispatch:x", "irq", "open:A", "arm sleep irq restore_failed"):
            with self.assertRaises(ValueError):
                contract_review.joint(("start ready "+body+" stopping off").split())
        with self.assertRaises(ValueError):
            contract_review.power(["on", "off"])

    def test_local_sdk_snapshot(self):
        import tempfile
        from scripts import sdk_probe as sdk
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as td:
            base = Path(td).resolve()
            for entry in sdk.HEADERS:
                p = base / entry
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(b"fixture")
            digest, _ = sdk.snapshot(base)
            with patch.object(sdk, "compile_headers") as compile_headers:
                sdk.verify_headers(base, digest)
                compile_headers.assert_called_once()
                p.write_bytes(b"other")
                with self.assertRaises(ValueError):
                    sdk.verify_headers(base, digest)
                compile_headers.assert_called_once()
                p.unlink()
                p.symlink_to(base / sdk.HEADERS[0])
                with self.assertRaises(ValueError):
                    sdk.snapshot(base)

    def test_same_revision_rollback_checks_both_decisions(self):
        rows = {k: dict(mode="inherit", evidence="a", source="downstream.md", scope="app")
                for k in ("DS-01", "DS-02")}
        a = dict(revision="a"*40, lock_sha256="c"*64, bin="app", rules=rows)
        rows["DS-01"].update(mode="exception", approval="a", reviewed=a["revision"],
                             reason="compat", expires="2099-01-01", exit="next", protection="guard")
        b, c = copy.deepcopy(a), copy.deepcopy(a)
        fields = [("DS-01", "approval"), ("DS-01", "evidence"), ("DS-02", "evidence")]
        for key, field in fields:
            b["rules"][key][field] = "b"
            c["rules"][key][field] = "c"
        delivery.check_rollback(a, c, previous=b)
        for history in (a, b):
            for key, field in fields:
                bad = copy.deepcopy(c)
                bad["rules"][key][field] = history["rules"][key][field]
                with self.subTest(key=key, field=field), self.assertRaises(ValueError):
                    delivery.check_rollback(a, bad, previous=b)

    def test_joint_clock_inventory_without_dma(self):
        for text in ("start ready stopping off", "start ready post:x stopping dispatch:x done:x off"):
            trace = dict(events=text.split(), clock={})
            report = contract_review.joint(trace)
            self.assertEqual(report["taken"], 0)
            self.assertEqual(report["dispatched"], text.count("done:"))
            trace["clock"]["unused"] = dict(start=0, at=1, wait=2, signals=["complete"])
            with self.assertRaises(ValueError):
                contract_review.joint(trace)
        with self.assertRaises(ValueError):
            contract_review.joint(dict(events="start ready open:A dma:A complete:A take:A idle:A release:A stop:A stopping off".split(), clock={}))

    @staticmethod
    def synthetic_header():
        # Invented padding and compact declarations, independent of vendor files.
        return b"""
        #define GPIO_BASE 0x4001d000u
        #define TIMM0_BASE 0x40013000u
        #define I2C0_BASE 0x40011000u
        #define SPIM0_BASE 0x4001a000u
        #define WDG_BASE 0x4001c000u
        #define ADC_BASE 0x40014000u
        enum { TIM0_0_IRQn = 9 };
        typedef struct { unsigned IODR, BSRR, OEN, PUE; } Bank;
        typedef struct { Bank GPIO[4]; unsigned gap[80], ALT[4]; } GPIO_MODULE_TypeDef;
        typedef struct { unsigned LoadCount, pad, ControlReg, EOI, IntStatus; } Channel;
        typedef struct { Channel TIM[6]; unsigned gap[14], TIM_ReloadCount[6]; } TIM_Module_TypeDef;
        typedef struct {
            unsigned IC_CON, IC_TAR, gap1[2], IC_DATA_CMD, IC_SS_SCL_HCNT, IC_SS_SCL_LCNT,
                gap2[5], IC_INTR_MASK, IC_RAW_INTR_STAT, gap3[2], IC_CLR_INTR,
                gap4[10], IC_ENABLE, IC_STATUS, gap5[2], IC_SDA_HOLD, IC_TX_ABRT_SOURCE,
                gap6[6], IC_ENABLE_STATUS, IC_FS_SPKLEN;
        } I2C_TypeDef;
        typedef struct {
            unsigned short CTRLR0, fill;
            unsigned gap, SSIENR, pad, SER, BAUDR, space[4], SR, IMR, reserved, RISR, tail[10], DR;
        } SPI_TypeDef;
        typedef struct { unsigned WDT_CR, gap[2], WDT_CRR, pad[3], WDT_RLD; } WDT_TypeDef;
        typedef struct { unsigned ADC_CR1, ADC_SR, ADC_FIFO, ADC_DATA, gap[2], ADC_CR2; } ADC_TypeDef;
        #define GPIO ((GPIO_MODULE_TypeDef *)GPIO_BASE)
        #define UART0_BASE 0x40016000u
        #define UART1_BASE 0x40017000u
        #define UART2_BASE 0x40015000u
        enum { UART1_IRQn = 6, UART2_IRQn = 29, UART_FIFO_DEPTH = 16, UART_USR_TFNF = 2, UART_USR_BUSY = 1,
               UART_LCR_DLAB = 128,
               UART_LSR_DR = 1, UART_LSR_TEMT = 64, UART_LSR_PFE = 128, UART_LSR_OE = 2,
               UART_LSR_PE = 4, UART_LSR_FE = 8, UART_LSR_BI = 16,
               UART_IT_RX_RECVD = 1, UART_IT_TX_EMPTY = 2, UART_IT_LINE_STATUS = 4,
               UART_IT_ID_TX_EMPTY = 2, UART_IT_ID_RX_RECVD = 4, UART_IT_ID_LINE_STATUS = 6,
               UART_IT_ID_CHAR_TIMEOUT = 12, UART_IT_ID_NO_INTERRUPT = 1 };
        typedef unsigned char uint8_t;
        typedef struct {
            union { unsigned RBR, THR, DLL; } OFFSET_0;
            union { unsigned DLH, IER; } OFFSET_4;
            union { unsigned IIR, FCR; } OFFSET_8;
            unsigned LCR, pad, LSR;
            unsigned space1[25], USR, space2[6], SFE;
        } UART_TypeDef;
        void UART_SendData(UART_TypeDef *, uint8_t);
        uint8_t UART_ReceiveData(UART_TypeDef *);
        """

    def test_synthetic_arm_header_contract(self):
        from scripts.sdk_probe import compile_headers
        header = self.synthetic_header()
        compile_headers({"mhscpu_uart.h": header})
        for alias in (b"RBR", b"THR", b"DLL", b"DLH", b"IER", b"IIR", b"FCR"):
            fields = header.replace(b"unsigned RBR, THR, DLL;", b"unsigned RBR; unsigned THR; unsigned DLL;")
            fields = fields.replace(b"unsigned DLH, IER;", b"unsigned DLH; unsigned IER;")
            fields = fields.replace(b"unsigned IIR, FCR;", b"unsigned IIR; unsigned FCR;")
            narrow = fields.replace(b"unsigned "+alias+b";", b"unsigned short "+alias+b";")
            with self.subTest(alias=alias, mutation="width"), self.assertRaises(ValueError):
                compile_headers({"mhscpu_uart.h": narrow})
        # Change one expected offset at a time, preserving valid field widths.
        from scripts import sdk_probe
        from unittest.mock import patch
        for member, offset in (("OFFSET_0.RBR", 0), ("OFFSET_0.THR", 0), ("OFFSET_0.DLL", 0),
                               ("OFFSET_4.DLH", 4), ("OFFSET_4.IER", 4), ("OFFSET_8.IIR", 8),
                               ("OFFSET_8.FCR", 8), ("LCR", 12), ("LSR", 20), ("USR", 124), ("SFE", 152)):
            wrong = sdk_probe.UART_PROBE.replace(f"UART_REG({member}, {offset})".encode(),
                                                 f"UART_REG({member}, {offset+4})".encode())
            with self.subTest(member=member), patch.object(sdk_probe, "UART_PROBE", wrong), self.assertRaises(ValueError):
                compile_headers({"mhscpu_uart.h": header})
        for old, new in ((b"0x40016000", b"0x40016004"), (b"OFFSET_8;", b"OFFSET_8[2];"),
                         (b"unsigned LCR,", b"unsigned short LCR, fill; unsigned"),
                         (b", LSR;", b"; unsigned short LSR;"),
                         (b"uint8_t UART_ReceiveData", b"unsigned UART_ReceiveData"),
                         (b"void UART_SendData", b"int UART_SendData")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                compile_headers({"mhscpu_uart.h": header.replace(old, new)})

    def test_mh_register_and_interrupt_drift(self):
        from scripts.sdk_probe import compile_headers
        header = self.synthetic_header()
        for old, new in (
            (b"0x40017000u", b"0x40016000u"),
            (b"UART1_IRQn = 6", b"UART1_IRQn = 5"),
            (b"0x40015000u", b"0x40017000u"),
            (b"UART2_IRQn = 29", b"UART2_IRQn = 6"),
            (b"UART_FIFO_DEPTH = 16", b"UART_FIFO_DEPTH = 8"),
            (b"UART_IT_ID_CHAR_TIMEOUT = 12", b"UART_IT_ID_CHAR_TIMEOUT = 4"),
            (b"UART_USR_TFNF = 2", b"UART_USR_TFNF = 1"),
            (b"UART_USR_BUSY = 1", b"UART_USR_BUSY = 2"),
            (b"UART_LCR_DLAB = 128", b"UART_LCR_DLAB = 64"),
            (b"UART_LSR_TEMT = 64", b"UART_LSR_TEMT = 32"),
            (b"UART_LSR_PFE = 128", b"UART_LSR_PFE = 0"),
            (b"UART_IT_LINE_STATUS = 4", b"UART_IT_LINE_STATUS = 8"),
            (b"0x4001d000u", b"0x4001d004u"),
            (b"gap[80]", b"gap[79]"),
            # Padding keeps every later register offset unchanged.
            (b"GPIO[4]; unsigned gap[80]", b"GPIO[3]; unsigned gap[84]"),
            (b"ALT[4]", b"ALT[3]"),
            (b"TIM[6]; unsigned gap[14]", b"TIM[4]; unsigned gap[24]"),
            (b"TIM_ReloadCount[6]", b"TIM_ReloadCount[4]"),
            (b"short CTRLR0, fill", b"char CTRLR0[2], fill[2]"),
            (b"ControlReg, EOI", b"EOI, ControlReg"),
            (b"TIM0_0_IRQn = 9", b"TIM0_0_IRQn = 10"),
            (b"gap[14]", b"gap[13]"),
            (b"IC_TX_ABRT_SOURCE", b"other"),
            (b"IC_ENABLE, IC_STATUS", b"IC_STATUS, IC_ENABLE"),
            (b"short CTRLR0, fill", b"CTRLR0"),
            (b"tail[10]", b"tail[11]"),
            (b"pad[3]", b"pad[4]"),
            (b"ADC_DATA, gap[2]", b"gap[2], ADC_DATA"),
        ):
            self.assertEqual(header.count(old), 1)
            with self.subTest(field=old), self.assertRaises(ValueError):
                compile_headers({"mhscpu_uart.h": header.replace(old, new)})

    def test_device_command_inventory(self):
        import os
        from unittest.mock import patch
        from scripts import assurance
        fw = "devices/firmware/fr8029d-bringup"
        expected = {
            "admission": ("devices", ["moteframe-ota --all-features", "moteframe-ota --all-features --all-targets",
                                      "ota-release-auth --lib --target", "ota-release-auth --test ota_ab"]),
            "roles": ("devices", ["compact-peripheral", "ble-host-trouble/central", "central --target",
                                  "ble-host-trouble/dual-role", "dual-role --target"]),
            "handoff": (fw, ["ble-ota-role-switch,qspi-config --test ota_roles --test ota_ab --test mic-session", "ble-ota-role-switch --lib --target",
                             "ble-dual-role-runner --lib --test dual_runner", "ota-release-auth --test dual_runner",
                             "ble-gatt-dle --test dual_runner", "ota-admission-trace --lib --test dual_runner",
                             "ble-gatt-probe,ota-release-auth --lib --test ota_ab", "--test board_radio -- --test-threads=8",
                             "ble-gatt-probe,ota-release-auth --lib --test ota_ab -- -D warnings",
                             "--test dual_runner -- -D warnings", "ble-dual-role-runner --lib --target"]),
            "mh1902t": (".", ["mh1902t-chip -- --check", "mh1902t-bringup/Cargo.toml -- --check",
                              "--frozen -p mh1902t-chip", "mh1902t-chip --all-features",
                              "--all-features --all-targets", "--all-features --target thumbv7m-none-eabi",
                              "mh1902t-chip --all-targets", "mh1902t-chip --target thumbv7m-none-eabi",
                              "moteframe-runtime-freertos --target thumbv7m-none-eabi",
                              "mh1902t-uart-irq --target thumbv7m-none-eabi",
                              "mh1902t-uart-irq --features uart1 --target thumbv7m-none-eabi",
                              "mh1902t-uart-irq --features uart2 --target thumbv7m-none-eabi",
                              "mh1902t-uart-irq --all-features --target thumbv7m-none-eabi",
                              "python3 -B -m scripts.runtime_probe", "python3 -B -m scripts.uart_probe",
                              "mh1902t-bringup/check.py", "mh1902t-bringup/check_faults.py -v"]),
            "recovery": (fw+"/tools", ["tclsh ../../../../scripts/probes/flash-evidence.tcl", "unittest discover -v"]),
        }
        self.assertEqual(expected.keys(), assurance.DEVICE_GROUPS.keys())
        for name, (folder, anchors) in expected.items():
            with patch.dict(os.environ, {}, clear=True), patch.object(assurance.subprocess, "run") as run, \
                    patch("builtins.print"):
                run.side_effect = map(outcomes, evidence.CHECKS[name])
                assurance.device_group(name)
                commands = [" ".join(call.args[0]) for call in run.call_args_list]
                self.assertEqual(len(set(commands)), len(anchors))
                for call, command, anchor in zip(run.call_args_list, commands, anchors, strict=True):
                    self.assertIn(anchor, command)
                    if "unittest" in anchor or anchor.endswith((".py", ".py -v")):
                        self.assertEqual(call.args[0][0], sys.executable)
                    self.assertEqual(call.kwargs["cwd"], ROOT / folder)
                    env = call.kwargs["env"]
                    if name == "mh1902t":
                        self.assertEqual(env["FREERTOS_KERNEL_DIR"], str(ROOT / "devices/target/fr8029d-freertos/kernel"))
                    self.assertEqual(env.get("TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE"),
                                     "8" if anchor == "ble-gatt-dle --test dual_runner" else None)

    def test_empty_success_cannot_sign_device_receipt(self):
        import subprocess
        from scripts import assurance
        from unittest.mock import patch
        for group in assurance.DEVICE_GROUPS:
            empty = subprocess.CompletedProcess([], 0, "", "Ran 0 tests in 0.000s\n\nOK\n")
            with self.subTest(group=group), patch.object(assurance, "receipt") as emit, \
                    patch.object(assurance.subprocess, "run", return_value=empty), patch("builtins.print"):
                with self.assertRaises(ValueError):
                    assurance.device_group(group)
                emit.assert_not_called()

    def test_ci_summary_links_only_matching_revision(self):
        import os
        import tempfile
        from scripts import assurance
        from unittest.mock import patch
        from io import StringIO
        job = "device-regression"
        args = [f"{key}={status}" for key, _, status in assurance.fields(job)]
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "summary"
            env = dict(GITHUB_STEP_SUMMARY=str(path), GITHUB_ACTIONS="true", GITHUB_REF="refs/heads/main",
                       GITHUB_REPOSITORY="byx-darwin/moteframe", GITHUB_SHA="a"*40,
                       GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="2")
            with patch.dict(os.environ, env, clear=True), patch.object(assurance.subprocess, "check_output",
                                                                      side_effect=lambda args, **kw: "a"*40+"\n" if args[1] == "rev-parse" else b""):
                with patch("sys.stdout", new_callable=StringIO) as output:
                    assurance.receipts(job, args)
                self.assertEqual(output.getvalue().count("MoteFrame evidence "), 1)
                self.assertIn("https://github.com/byx-darwin/moteframe/actions/runs/123/attempts/2", path.read_text())
                self.assertIn("a"*40, path.read_text())
                self.assertIn("Hardware and production SDK qualification", path.read_text())
                self.assertNotIn("separate MH1902T P1", path.read_text())
                for key, value in (("GITHUB_SHA", "b"*40), ("GITHUB_RUN_ID", "x"),
                                   ("GITHUB_RUN_ATTEMPT", "0"), ("GITHUB_REPOSITORY", "bad/path)"), ("GITHUB_STEP_SUMMARY", "")):
                    with patch.dict(os.environ, {key: value}), self.assertRaises(ValueError):
                        assurance.receipts(job, args)
                del os.environ["GITHUB_STEP_SUMMARY"]
                with self.assertRaises(ValueError):
                    assurance.receipts(job, args)

    def test_fault_replay_requires_both_directions_and_each_cut(self):
        from scripts import assurance
        lines = ["MF_RESET_SEED=42"]
        for direction, offset, cuts in (
                ("A -> B", 6134, ((2227, 0, 4), (488, 22, 5), (577, 18, 6))),
                ("B -> A", 6508, ((2148, 6, 6), (1226, 44, 2), (1084, 45, 5)))):
            lines.append(f"{direction} download offset={offset}")
            for stage, triple in zip(("Publish", "Attempt", "Confirm"), cuts, strict=True):
                for op, prefix in zip((0, 1, 2, 2), (*triple, 8), strict=True):
                    lines.append(f"{direction} {stage} operation={op} persisted={prefix}")
        text = "\n".join(lines)
        assurance.reset_trace(text, 42)
        with self.assertRaises(ValueError):
            assurance.reset_trace(text.replace("SEED=42", "SEED=43"), 43)
        for bad in (text.replace("42", "43"), text.replace("B -> A", "A -> B"),
                    text.replace("=2227", "=2228"), text.replace("=6134", "=4095"),
                    text.replace("persisted=8\n", "persisted=1\n"), text + "\n" + lines[1],
                    text.replace(lines[4], ""), text.replace("Confirm", "Attempt")):
            with self.assertRaises(ValueError):
                assurance.reset_trace(bad, 42)

    def test_fault_replay_uses_host_only_and_fails_closed(self):
        import os
        from unittest.mock import patch
        from scripts import assurance
        with patch.object(assurance, "run_device_command") as run, patch("builtins.print"):
            for seed, rounds in ((-1, 1), (1 << 32, 1), (0, 0), (0, 33)):
                with self.assertRaises(ValueError):
                    assurance.fault_replay(seed, rounds, 8)
            run.assert_not_called()
            run.return_value = ""
            with self.assertRaises(ValueError):
                assurance.fault_replay(1, 1, 8)
            run.reset_mock()
            with patch.dict(os.environ, {"GITHUB_OUTPUT": "forbidden"}), patch.object(assurance, "reset_trace"):
                assurance.fault_replay(0xffffffff, 2, 1)
            self.assertEqual(run.call_count, 4)
            for call in run.call_args_list:
                cmd, cwd, env, check = call.args
                self.assertTrue(cmd.startswith("cargo test --locked --offline "))
                self.assertNotIn("--target", cmd)
                self.assertIn("--test-threads=1", cmd)
                self.assertEqual(cwd, "devices/firmware/fr8029d-bringup")
                self.assertNotIn("GITHUB_OUTPUT", env)
                self.assertIs(check[0], evidence.rust)
            self.assertEqual([c.args[2]["MF_RESET_SEED"] for c in run.call_args_list[:2]], ["4294967295", "0"])
            self.assertEqual(run.call_args_list[-1].args[2]["TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE"], "8")

    def test_combo_requires_shared_nor_case(self):
        check = evidence.CHECKS["handoff"][0]
        name = "mic_ota::capture_save_cancel_and_restart_on_shared_nor"
        self.assertIn(name, check[1])
        log = outcomes(check).stdout
        verify, *args = check
        verify(log, *args)
        for replacement in ("", f"test {check[1][0]} ... ok\n"):
            with self.assertRaises(ValueError):
                verify(log.replace(f"test {name} ... ok\n", replacement), *args)

    def test_exact_guide_cargo_environment_is_local(self):
        import os
        from unittest.mock import patch
        from scripts import guide_cases
        with patch.dict(os.environ, CARGO_INCREMENTAL="1", GITHUB_OUTPUT="private"), \
                patch.object(guide_cases.subprocess, "run") as run, patch("builtins.print"):
            run.return_value = outcomes((evidence.rust, ("case",)))
            run.return_value.stdout = run.return_value.stdout.rstrip(";\n") + "; finished in 0s\n"
            guide_cases.run_case("case", ["cargo", "test"], ROOT)
            env = run.call_args.kwargs["env"]
            self.assertEqual(env["CARGO_INCREMENTAL"], "0")
            self.assertNotIn("GITHUB_OUTPUT", env)
            self.assertEqual(os.environ["CARGO_INCREMENTAL"], "1")

    def test_framework_matrix_counts_all_applicable_cells(self):
        from scripts import acceptance_report as report
        doc = report.MATRIX.read_text(encoding="utf-8")
        table = report.matrix_table(doc)
        self.assertEqual(doc.count(table), 1)
        row = next(line for line in doc.splitlines() if line.startswith("| L3-30 | D6 |"))
        base = row.rsplit("|", 3)[0]
        partial = doc.replace(row, base + "| 已验 | 部分 |")
        self.assertEqual(report.matrix_table(partial), report.matrix_table(doc.replace(row, base + "| 部分 | 部分 |")))
        self.assertNotEqual(report.matrix_table(partial), report.matrix_table(doc.replace(row, base + "| 已验 | 已验 |")))
        for invalid in ("", row + "\n" + row, base + "| 已验 | 不适用 |",
                        base + "| 已验 |", base + "| 未定义 | 部分 |",
                        row + "\n" + base.replace("| L3-", "|  L3-") + "| 已验 | 失败 |",
                        "<!--\n" + row + "\n-->", "\n" + row):
            with self.assertRaises(ValueError):
                report.matrix_table(doc.replace(row, invalid))
        for invalid in (doc.replace("| 裸机 | FreeRTOS |", "| 裸机 | 裸机 |"),
                        doc.replace("不适用 · 无蓝牙", "已验", 1),
                        row + "\n" + doc.replace(row, "")):
            with self.assertRaises(ValueError):
                report.matrix_table(invalid)

    def test_device_outcomes_cannot_be_substituted(self):
        from scripts import assurance
        from unittest.mock import patch
        self.assertEqual(len(set(evidence.UART1)), 26)
        self.assertEqual(len(set(evidence.UART2)), 14)
        self.assertEqual(len(set(evidence.QSPI_READ)), 16)
        self.assertEqual(len(set(evidence.QSPI_MODEL)), 15)
        self.assertEqual(len(set(evidence.QSPI_DISCOVERY)), 13)
        self.assertEqual((len(evidence.FAULTS), len(evidence.RECOVERY), len(evidence.REPLAY)), (40, 16, 17))
        self.assertEqual(evidence.CHECKS.keys(), assurance.DEVICE_GROUPS.keys())
        for name, checks in evidence.CHECKS.items():
            results = list(map(outcomes, checks))
            for i, check in enumerate(checks):
                if not check:
                    continue
                channel = "stderr" if check[0] is evidence.python_suite else "stdout"
                text = getattr(results[i], channel)
                first, rest = text.split("\n", 1)
                variants = ["", rest, first+"\n"+text, "other\n"+rest]
                if check[0] is evidence.python_suite:
                    variants += [text.replace("... ok", "... skipped 'test'", 1), text.replace("OK", "OK (skipped=1)"),
                                 text.replace(check[1][0], "wrong.Class."+check[1][0].split(".")[-1])]
                if check[0] is evidence.rust:
                    variants += [text+"test result: FAILED. 1 failed\n",
                                 text+"test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out;\n",
                                 text.replace("... ok", "... ignored", 1), text.replace(check[1][0], "replacement"),
                                 text.replace("0 filtered", "1 filtered")]
                    if evidence.UART1[0] in check[1]:
                        variants.extend(text.replace(test, "another_test", 1) for test in evidence.UART1 + evidence.UART2
                                        + evidence.QSPI_READ + evidence.QSPI_MODEL + evidence.QSPI_DISCOVERY)
                    if len(check) == 3:
                        variants.append(text.replace(check[2][0], "replacement"))
                if check[0] is evidence.task_probe:
                    variants += [text.replace("2048", "1024"), text.replace("IRQ6", "IRQ9"),
                                 text.replace("rejected ", ""), text.replace("2392", "128"),
                                 text.replace("4760", "65537"), text.replace("a"*64, "a"*63),
                                 text.replace("4760", "1"), text.replace("2392", "2048")]
                if check[0] is evidence.uart_probe:
                    variants += [text.replace("uart2", "uart1"), text.replace("freertos", "bare"),
                                 text.replace("dual rx", "uart2 rx"), text.replace("masks ", "", 1),
                                 text.replace("fault isolated", "fault"), text.replace("5800", "65537"),
                                 text.replace("512 B", "1 B"), text.replace("2560 B", "2048 B"),
                                 text.replace("MSP=2048", "MSP=1024"), text.replace("stacks=0", "stacks=2048"),
                                 text.replace("5"*64, "4"*64), text.replace("3"*64, "3"*63), text+"FAIL\n"]
                if check[0] is evidence.qemu:
                    variants += [text.replace("freertos", "bare"), text.replace("sdk-replay,adc ", "sdk-replay,spi "),
                                 text.replace("IRQ9", "IRQ8", 1), text.replace(", IRQ6 RX/TX", "", 1),
                                 text.replace("sdk-replay,uart1 ", "sdk-replay ", 1),
                                 text.replace(", IRQ29 RX/TX", "", 1),
                                 text.replace("sdk-replay,uart2 ", "sdk-replay,uart1 ", 1),
                                 text.replace("sdk-replay,uart1,uart2 ", "sdk-replay,uart2 ", 1)]
                for bad in variants:
                    attempt = copy.deepcopy(results)
                    setattr(attempt[i], channel, bad)
                    with self.subTest(group=name, command=i), patch.object(assurance, "receipt") as emit, \
                            patch.object(assurance.subprocess, "run", side_effect=attempt), patch("builtins.print"):
                        with self.assertRaises(ValueError):
                            assurance.device_group(name)
                        emit.assert_not_called()

    def test_recovery_requires_tail_and_deferred_images_match_ota(self):
        from scripts.guide_cases import OTA
        with self.assertRaises(ValueError):
            evidence.flash("\n".join(evidence.FLASH[:2]))
        self.assertEqual(OTA, dict(digest=evidence.IMAGES, signed=evidence.SIGNED_IMAGES[2:],
                                   manifest=evidence.SIGNED_IMAGES[2:3],
                                   dp=("actual_role_slot_images_resume_and_confirm_or_roll_back",)))

    def test_budget_migration_and_rollback(self):
        import tempfile
        rules = {k: dict(mode="inherit", evidence="migrated", source="downstream.md", scope="app")
                 for k in ("DS-01", "DS-02")}
        profile = dict(target="thumbv7m-none-eabi", features=[], framework={"core": []})
        image = dict(product_revision="d"*40, source="src/main.rs", runtime="bare",
                     elf_sha256="b"*64, flash=256, static_ram=16, msp=128, tasks=0)
        legacy = dict(revision="a"*40, lock_sha256="c"*64, bin="demo", rules=rules, profile=profile, artifact=image)
        with self.assertRaises(ValueError):
            delivery.validate_record(legacy)
        values = {k: image[k] for k in ("flash", "static_ram", "msp", "tasks")}
        limits = dict(limit=values, baseline=values, minimum=dict(msp=128, tasks=0), growth=dict.fromkeys(values, 0))
        old = dict(target=profile["target"], source=image["source"], runtime="bare", task_symbols=[])
        migrated = dict(old, chip="demo", board="evb", features=[], framework=profile["framework"])
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as folder, patch.object(
                delivery, "linked_bytes", return_value=dict(values, elf_sha256=delivery.digest(b"image"))):
            elf, policy = Path(folder) / "app", Path(folder) / "policy"
            elf.write_bytes(b"image")
            def index(inventory, ceiling, evidence_id):
                policy.write_text(json.dumps(dict(demo=dict(limits, inventory=inventory, limit=dict(values, flash=ceiling)))))
                row = copy.deepcopy(legacy)
                row["artifact"].update(chip="demo", board="evb", elf_sha256=delivery.digest(elf.read_bytes()),
                                       budget_sha256=delivery.digest(policy.read_bytes()))
                row["rules"]["DS-02"]["evidence"] = evidence_id
                return row
            with self.assertRaisesRegex(ValueError, "inventory"):
                delivery.check_artifact(index(old, 256, "old"), elf, policy)
            a = index(migrated, 256, "migrated")
            delivery.check_artifact(a, elf, policy)
            b = index(migrated, 257, "relaxed")
            delivery.upgrade(a, b)
            delivery.check_artifact(b, elf, policy)
            with self.assertRaisesRegex(ValueError, "digest"):
                delivery.check_artifact(a, elf, policy)
            c = index(migrated, 256, "reverified")
            b["artifact"]["product_revision"] = "f"*40
            delivery.check_rollback(a, c, previous=b)
            relaxed = copy.deepcopy(c)
            relaxed["artifact"]["budget_sha256"] = b["artifact"]["budget_sha256"]
            with self.assertRaisesRegex(ValueError, "rollback artifact"):
                delivery.check_rollback(a, relaxed, previous=b)
            delivery.check_artifact(c, elf, policy)

    def test_nor_tail_must_cover_distinct_states(self):
        import shutil
        import subprocess
        import tempfile
        if not shutil.which("tclsh"):
            self.skipTest("requires Tcl, mandatory in the device recovery group")
        with tempfile.TemporaryDirectory() as tmp:
            probe = Path(tmp) / "scripts/probes/flash-evidence.tcl"
            probe.parent.mkdir(parents=True)
            shutil.copyfile(ROOT / "scripts/probes/flash-evidence.tcl", probe)
            model = Path(tmp) / "devices/firmware/fr8029d-bringup/tools/test_flash_trial.tcl"
            model.parent.mkdir(parents=True)
            fixture = """
proc trial {action} { if {[info exists ::sector]} { error damaged } }
set cuts {}
for {set n 0} {$n < 34} {incr n} { lappend cuts $n }
foreach cut $cuts { trial restore }
foreach {sector index} {app 10 header 32 header 56} { catch {trial restore} }
"""
            for replace, passed in (("", True), ("lset cuts 1 0", False), ("return", False)):
                model.write_text(fixture.replace("foreach cut", replace+"\nforeach cut"))
                result = subprocess.run(["tclsh", str(probe)], capture_output=True, text=True)
                self.assertEqual(result.returncode == 0, passed)
                self.assertEqual(evidence.FLASH[-1] in result.stdout, passed)


class ProbeAndHistoryTests(unittest.TestCase):
    def test_mac_self_tests_are_distinct_from_builds(self):
        from scripts import assurance as gate
        from unittest.mock import patch
        job = gate.JOBS["mac-probe-regression"]
        self.assertEqual({k for k, (_, outputs) in job.items() if not outputs and k not in gate.PREPARATIONS},
                         {"type_peripheral", "type_ota", "secure_build", "mic1", "m4"})
        self.assertEqual(len(set(gate.SWIFT_PASS.values())), 8)
        for key, line in gate.SWIFT_PASS.items():
            with patch.object(gate, "receipt") as emit:
                for bad in ("", line+"\n"+line, "SKIP\n"+line, line+" partial",
                            gate.SWIFT_PASS["faults" if key == "ota" else "ota"]):
                    with self.assertRaises(ValueError):
                        gate.swift_result(key, bad)
                emit.assert_not_called()
                gate.swift_result(key, line+"\n")
                emit.assert_called_once_with("tested")

    def test_nonzero_exit_cannot_issue_swift_receipt(self):
        import os
        import subprocess
        import tempfile
        from scripts import assurance as gate
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / "result"
            command, _ = gate.swift_test("ota", "echo 'BLE OTA client tests passed'; exit 7")
            result = subprocess.run(["bash", "-ec", command], cwd=ROOT,
                                    env=dict(os.environ, GITHUB_OUTPUT=str(output)), capture_output=True)
            self.assertEqual(result.returncode, 7)
            self.assertFalse(output.exists())

    def test_stack_gate_is_required_even_without_assertions(self):
        import subprocess
        from scripts import assurance as gate
        path = ROOT / "devices/firmware/fr8029dp-bringup/tools/check_gatt_client_stack.py"
        result = subprocess.run([sys.executable, "-O", "-B", str(path), "absent.elf"],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires assertions", result.stderr)
        workflow = (ROOT / ".github/workflows/check.yml").read_text()
        for part in ("        id: stack", "steps.stack.outputs.gatt_stack",
                     "tools/check_gatt_client_stack.py", "--profile gatt"):
            self.assertIn(part, workflow)
            with self.assertRaises(ValueError):
                gate.workflow(workflow.replace(part, ""))
        self.assertIn(("stack.gatt_stack", "steps.stack.outputs.gatt_stack", "passed"),
                      list(gate.fields("device-regression")))

    def test_product_history_independent_of_framework(self):
        import subprocess
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            clean = fixture_git_env(tmp)
            def git(*args):
                return subprocess.check_output(["git", "-c", "core.hooksPath=/dev/null",
                    "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                    "-c", "commit.gpgSign=false", *args], cwd=tmp, env=clean, text=True).strip()

            def commit(name):
                git("commit", "--quiet", "--allow-empty", "-m", name)
                return {"artifact": {"product_revision": git("rev-parse", "HEAD")}}

            git("init", "-q", "--template=")
            first, second = commit("one"), commit("two")
            git("checkout", "--quiet", "--detach", first["artifact"]["product_revision"])
            other = commit("other")
            delivery.product_history(tmp, first, second)
            delivery.product_history(tmp, second, second)
            for old in (second, other, {"artifact": {"product_revision": "a"*40}}):
                with self.assertRaises(ValueError):
                    delivery.product_history(tmp, old, first if old == second else second)

            # Exercise the delivery entry point with a *constant* framework pin.
            product = Path(tmp)
            (product / "Cargo.toml").write_text('[[bin]]\nname="demo"\n')
            lock = product / "Cargo.lock"
            lock.write_text('version=4\n[[package]]\nname="demo"\nversion="0.1.0"\n')
            framework = delivery.git_output(ROOT, "rev-parse", "HEAD").strip()

            def write_index(name, commit):
                path = product / name
                rules = {key: dict(source="downstream.md", scope="app", mode="inherit", evidence=name)
                         for key in ("DS-01", "DS-02")}
                artifact = dict(commit["artifact"], source="src/main.rs", runtime="bare", chip="example",
                                board="evb", budget_sha256="a"*64, elf_sha256="b"*64,
                                flash=256, static_ram=16, msp=128, tasks=0)
                profile = dict(target="thumbv7m-none-eabi", features=[], framework={"core": []})
                path.write_text(json.dumps(dict(bin="demo", revision=framework, rules=rules,
                    lock_sha256=delivery.digest(lock.read_bytes()), profile=profile, artifact=artifact)))
                return path

            with self.assertRaisesRegex(ValueError, "product fast-forward"):
                delivery.downstream(write_index("candidate", first), "demo", write_index("previous", second),
                                    elf=product / "demo.elf", budget=product / "budget.json")

    def test_kernel_preflight_with_isolated_checkout(self):
        import os
        import subprocess
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp).resolve()
            kernel = folder / "kernel"
            config = folder / "firmware/demo/freertos"
            for directory in (kernel / "include", kernel / "portable/GCC/ARM_CM33_NTZ/non_secure",
                              config / "freestanding", folder / "runtimes/freertos"):
                directory.mkdir(parents=True)
            env = {k:v for k,v in os.environ.items() if not k.startswith("GIT_")}
            env.update(OUT_DIR=str(folder), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

            def git(*args):
                return subprocess.check_output(["git", "-c", "core.hooksPath=/dev/null",
                    "-c", "user.name=Test", "-c", "user.email=test@example.invalid", *args],
                    cwd=kernel, env=env, text=True).strip()

            bridge = folder / "runtimes/freertos/moteframe_freertos.h"
            bridge.write_text("shared")
            git("init", "-q")
            for name in ("tasks.c", "list.c", "include/task.h", "portable/GCC/ARM_CM33_NTZ/non_secure/portmacro.h"):
                (kernel / name).write_text("reference\n")
            git("add", ".")
            git("commit", "-qm", "reference")
            pin = git("rev-parse", "HEAD")
            src = (ROOT / "devices/runtimes/freertos/verify.rs").read_text()
            original = "0adc196d4bd52a2d91102b525b0aafc1e14a2386"
            self.assertEqual(src.count(original), 1)
            for chip in ("fr8026d", "fr8029d", "fr8029dp"):
                build = (ROOT / f"devices/firmware/{chip}-bringup/build.rs").read_text()
                self.assertIn('path = "../../runtimes/freertos/verify.rs"', build)
                self.assertLess(build.index("verify::kernel("), build.index('let config = root.join("freertos")')
                                if chip != "fr8029d" else build.index("Ok(kernel)"))
            # Substitute only the test commit. No network or real SDK is required.
            (folder / "Cargo.toml").write_text(
                '[package]\nname="kernel-test"\nversion="0.1.0"\nedition="2021"\n'
                '[lib]\npath="lib.rs"\n[workspace]\n')
            (folder / "lib.rs").write_text("#![no_std]\n")
            env["CARGO_TARGET_DIR"] = str(folder / "target")
            test = folder / "build.rs"
            test.write_text(src.replace(original, pin) + '''
fn main() -> Result<(), Box<dyn Error>> {
    kernel(&Path::new("kernel").canonicalize()?, Path::new("firmware/demo"))
}
''')
            def probe(reason=None):
                r = subprocess.run(["cargo", "check", "--offline", "--quiet", "--manifest-path",
                                    str(folder / "Cargo.toml")], cwd=ROOT, env=env, text=True, capture_output=True)
                if reason:
                    self.assertNotEqual(r.returncode, 0)
                    self.assertIn(reason, r.stderr)
                else:
                    self.assertEqual(r.returncode, 0, r.stderr)

            probe()
            bridge.unlink()
            probe("bridge")
            bridge.symlink_to(kernel / "tasks.c")
            probe("bridge")
            bridge.unlink()
            bridge.write_text("shared")
            for header in (config / bridge.name, config / "task.h", config / "freestanding/portmacro.h",
                           folder / "runtimes/freertos/task.h"):
                header.write_text("shadow")
                probe("shadowed")
                header.unlink()
            (kernel / ".git/info/exclude").write_text("ignored.h\n")
            for name in ("ignored.h", "other.h"):
                (kernel / name).write_text("extra")
                probe("dirty")
                (kernel / name).unlink()
            git("update-index", "--assume-unchanged", "tasks.c")
            probe()
            task = kernel / "tasks.c"
            stamp = task.stat().st_mtime_ns
            task.write_text("different\n")
            os.utime(task, ns=(stamp, stamp))
            probe("input bytes")
            task.write_text("reference\n")
            os.utime(task, ns=(stamp, stamp))
            probe()
            git("commit", "--allow-empty", "-qm", "other")
            probe("V11.2.0")

    def test_gatt_terminal_and_stack_boundaries(self):
        good = dict(statuses=[0, 1, 6], phase=4,
                    requests=[b"\x0a\x0c\0", b"\x12\x0d\0\x01\0",
                              b"\x12\x0c\0" + bytes(range(1, 21)), b"\x12\x0c\0\xa1\x01"],
                    completed_tx=(3, b"\x02\x13"), tx_pending=False, cleared=bytes(20), timing=(4, 1000000, 11, 1000000),
                    stack=4096, watermark=512, live=512)
        evidence.gatt_replay(**good)
        self.assertIn("1000000/1000000 µs", evidence.gatt_summary("a"*64, 512, 512, good["timing"]))
        for change in (dict(statuses=[0, 1]), dict(phase=3), dict(requests=good["requests"][1:]),
                       dict(completed_tx=None), dict(tx_pending=True), dict(completed_tx=(2, b"\x02\x13")), dict(cleared=b"\x01"*20), dict(timing=(4, 1000000, 10, 1)),
                       dict(timing=(4, 1000000, 11, 1000001)), dict(live=511), dict(watermark=511),
                       dict(live=4096), dict(watermark=4096)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                evidence.gatt_replay(**(good | change))

    def test_build_helper_is_the_only_new_public_path(self):
        from scripts.check_boundary import allowed
        for filename in ("verify.rs", "verify.rs.bak", "verify.c", "other.rs", "kernel/tasks.c"):
            self.assertEqual(allowed("devices/runtimes/freertos/" + filename), filename == "verify.rs")

    def test_elf_copies_required_for_both_slots(self):
        from scripts.assurance import workflow
        text = (ROOT / ".github/workflows/check.yml").read_text()
        for marker in ('scripts/release_linux.py budget', '$dp_stem.elf', '$images/$runtime-$slot-$role.elf'):
            with self.subTest(marker=marker):
                self.assertEqual(text.count(marker), 1)
                with self.assertRaisesRegex(ValueError, "retention"):
                    workflow(text.replace(marker, "missing"))
