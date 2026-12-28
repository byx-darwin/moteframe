"""Offline regressions for artifact, migration, CI and guide maintenance."""
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts import assurance, delivery, profile_checks, ci_details


class ImageAndFeatures(unittest.TestCase):
    def test_isa_contract_by_target(self):
        from scripts.tests.test_verification import Attributes
        for chip in delivery.PLATFORMS:
            mh = chip == "mh1902t"
            arch, thumb = (10, 2) if mh else (17, 3)
            fields = bytes([6, arch, 7, 77, 8, 0, 9, thumb])
            def check(data, flags=0x05000200):
                profile_checks.arm_attributes(Attributes.sample(data), chip, flags)
            for bad in (fields[:-1]+bytes([5-thumb]), fields[:-1]+b"\0", fields+b"\x09\x03",
                        fields[:5]+b"\x01"+fields[6:], fields[:-2], fields+b"\x1c\x01",
                        fields+b"\x05cortex-m4\0", fields+b"\x06\x11",
                        fields+b"\x12\x7f", fields+b"\x43\xff.09\0", fields+b"\x1e\x7f"):
                with self.subTest(chip=chip, bad=bad), self.assertRaises(ValueError):
                    check(bad)
            with self.assertRaises(ValueError):
                check(fields, 0x05000400)
            check(fields)

    def test_elf_reader_contract(self):
        from scripts.arm_image import check_elf
        from scripts.tests.test_verification import Attributes
        class Section(dict):
            name = ".ARM.attributes"
            def data(self):
                return Attributes.sample()
        class Image(dict):
            elfclass, little_endian = 32, True
            def iter_sections(self):
                return self.sections
        image = Image(e_machine="EM_ARM", e_type="ET_EXEC", e_flags=0x05000200)
        section = Section(sh_type="SHT_ARM_ATTRIBUTES", sh_size=len(Attributes.sample()), sh_flags=0)
        header = struct.pack("<16sHHIIIIIHHHHHH", b"\x7fELF\x01\x01\x01", 2, 40, 1,
                             0, 52, 0, 0x05000200, 52, 32, 1, 40, 1, 0)
        def validate(data, sections):
            image.stream = io.BytesIO(data)
            image.sections = sections
            check_elf(image, "fr8029dp", "thumbv8m.main-none-eabi")
        validate(header, [section])
        for sections in ([], [section, section]):
            with self.assertRaises(ValueError):
                validate(header, sections)
        for offset, value in ((6, 0), (20, 0), (36, 8), (40, 1)):
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                validate(header[:offset]+bytes([value])+header[offset+1:], [section])

    def test_default_dependency_activation(self):
        path = "Cargo.toml"
        for edge in ("dep:chip", "chip/i2c", "chip", "chip?/spi"):
            for optional in ("true","false"):
                old = (f'[features]\ndefault=["bundle"]\nbundle=["{edge}"]\n'
                       f'[dependencies]\nchip={{optional={optional},features=["base"]}}\n')
                with patch.object(delivery, "manifest_at", side_effect=[old,old.replace("base","io")]):
                    delta = delivery.review_scope([path], "a","b")["forwarding"][path]
                self.assertEqual(delta["default_reachable"], [])
                expected = [] if edge == "chip?/spi" and optional == "true" else ["dependencies.chip"]
                self.assertEqual(delta["default_dependencies"], expected)

    def test_transitive_feature_change(self):
        path = "devices/boards/fr8029d-evb/Cargo.toml"
        old = ('[features]\ndefault=["bundle"]\nbundle=["mic1"]\nmic1=["chip/saradc"]\n'
               '[dependencies]\nchip={package="chip-a",default-features=false,features=["base"]}\n')
        new = old.replace('"chip/saradc"', '"chip/saradc","chip/i2c0"').replace('false','true')
        with patch.object(delivery, "manifest_at", side_effect=[old, new]):
            result = delivery.review_scope([path], "a", "b")
        self.assertEqual(result["defaults"], {})
        self.assertIn("chip/i2c0", json.dumps(result.get("forwarding")))
        delta = result["forwarding"][path]
        self.assertEqual(delta["features"]["mic1"]["after"], ["chip/i2c0", "chip/saradc"])
        self.assertTrue(delta["dependencies"]["dependencies.chip"]["after"]["default-features"])
        self.assertIn("mic1", delta["default_reachable"])

    def test_nondefault_and_workspace_edges(self):
        old = ('[features]\ndefault=["a"]\na=["b"]\nb=["a"]\nopt=["dep:chip"]\n'
               '[workspace.dependencies]\nchip={features=["base"],path="/private/path"}\n')
        new = old.replace('"dep:chip"', '"chip?/spi"').replace('"base"', '"io"')
        with patch.object(delivery, "manifest_at", side_effect=[old, new]):
            result = delivery.review_scope(["Cargo.toml"], "a", "b")
        self.assertIn("chip?/spi", json.dumps(result.get("forwarding")))
        self.assertNotIn("/private", json.dumps(result))
        diff = result["forwarding"]["Cargo.toml"]
        self.assertEqual(diff["default_reachable"], [])
        self.assertEqual(diff["dependencies"]["workspace.dependencies.chip"]["after"]["features"], ["io"])


class CheckoutTests(unittest.TestCase):
    def test_checkout_must_stay_clean(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            def git(*args):
                env = {k:v for k,v in os.environ.items() if not k.startswith("GIT_")}
                env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
                return subprocess.check_output(["git", "-c", "commit.gpgSign=false", *args], cwd=root, text=True, env=env).strip()
            git("init", "-q")
            (root/".gitignore").write_text("target/\n")
            source = root / "source"
            source.write_text("baseline")
            git("add", ".gitignore", "source")
            git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "-c",
                "core.hooksPath=/dev/null", "commit", "-qm", "baseline")
            (root/"target").mkdir()
            (root/"target/report").write_text("retained")
            env = dict(GITHUB_ACTIONS="true", GITHUB_REF="refs/heads/main", GITHUB_REPOSITORY="byx-darwin/moteframe",
                       GITHUB_RUN_ID="12", GITHUB_RUN_ATTEMPT="1", GITHUB_SHA=git("rev-parse", "HEAD"),
                       GITHUB_STEP_SUMMARY=str(root/"target"/"summary"))
            env.update({k:v for k,v in os.environ.items() if not k.startswith(("GIT_", "GITHUB_"))})
            with (patch.object(assurance, "ROOT", root), patch.dict(os.environ, env, clear=True),
                  patch("sys.stdout", new_callable=io.StringIO) as output):
                for job in assurance.JOBS:
                    args = [k+"="+v for k,_,v in assurance.fields(job)]
                    assurance.receipts(job, args)
                    with patch.dict(os.environ, GITHUB_SHA="b"*40), self.assertRaises(ValueError):
                        assurance.receipts(job, args)
                    for change in ("untracked", "worktree", "index"):
                        path = root/"extra" if change == "untracked" else source
                        path.write_text("changed")
                        if change == "index":
                            git("add", "source")
                        with self.subTest(job=job, kind=change), self.assertRaises(ValueError):
                            assurance.receipts(job, args)
                        self.assertEqual(path.read_text(), "changed")
                        if change == "untracked":
                            path.unlink()
                        else:
                            source.write_text("baseline")
                            git("add", "source")
            self.assertEqual(output.getvalue().count("MoteFrame evidence "), len(assurance.JOBS))
            self.assertEqual((root/"target/report").read_text(), "retained")


class PythonTests(unittest.TestCase):
    def test_both_jobs_require_test_receipts(self):
        for job, key in (("offline-regression","portable"), ("device-regression","python_tests")):
            self.assertIn("python", assurance.JOBS[job][key][1])
        workflow = (assurance.ROOT/".github/workflows/check.yml").read_text()
        for word in ("MF_PORTABLE_PYTHON", "MF_PYTHON_TESTS_PYTHON"):
            with self.assertRaises(ValueError):
                assurance.workflow(workflow.replace(word, "DROPPED"))

    def test_required_execution(self):
        from scripts import python_cases
        class Demo(unittest.TestCase):
            def test_one(self):
                with self.subTest(index=0):
                    self.assertTrue(True)
            @unittest.skip("synthetic")
            def test_skip(self):
                pass
            def test_two(self):
                pass
            def test_failure(self):
                self.fail()
        one, two, skip, failed = [Demo("test_"+suffix) for suffix in ("one","two","skip","failure")]
        def check(cases, required=(one,), allowed=()):
            return python_cases.verify(unittest.TestSuite(cases), {python_cases.name(t) for t in required},
                                       {python_cases.name(t) for t in allowed}, io.StringIO())
        for cases in ([], [two], [one,one], [one,skip], [one,failed]):
            with self.assertRaises(ValueError):
                check(cases)
        with self.assertRaises(ValueError):
            check([skip], (skip,), (skip,))
        check([two,one])
        check([one,skip], allowed=(skip,))
        with self.assertRaises(ValueError):
            check([one,two,two])


class SwiftEvidence(unittest.TestCase):
    def test_mac_evidence(self):
        from scripts import acceptance_report as ar
        self.assertIn("mac-probe-regression", ci_details.SPECIAL)
        job = "mac-probe-regression"
        stamp = "2026-01-01T00:00:00Z"
        steps = [dict(name=s, started_at=stamp, completed_at=stamp, conclusion="success",
                      status="completed") for s in ar.step_names(job)]
        doc = dict(name=job, head_sha="a"*40, run_id=10, run_attempt=2, head_branch="main", steps=steps)
        log = ["Complete job name: "+job]
        for key,(command,_) in list(ar.JOBS[job].items())[1:]:
            log.extend(["##[group]Run "+command, "##[endgroup]"])
            log.extend(assurance.SWIFT_PASS.get(key, "").splitlines())
        from scripts.tests.test_verification import receipt_lines
        log.extend(["##[group]Run python3 -B scripts/assurance.py receipts "+job, *receipt_lines(job), "##[endgroup]",
                    ci_details.identity("a"*40,10,2,job,"refs/heads/main")])
        text = "".join(stamp+" "+line+"\n" for line in log)
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            def check(content):
                (directory/(job+".log")).write_text(content)
                return ar.special_details(directory, doc, ar.step_names(job))
            ok, note = check(text)
            self.assertTrue(ok)
            self.assertIn("8/8", note)
            self.assertIn("5/5", note)
            marker = assurance.SWIFT_PASS["ota"]
            extra = "\n"+stamp+" "
            self.assertTrue(check(text.replace(marker, "probe.swift:2:1: warning: test"+extra+marker))[0])
            group = extra.join(["##[group]Run alternative", "##[endgroup]", "##[error]failure", marker])
            compile_cmd = assurance.JOBS[job]["type_peripheral"][0]
            head = "##[group]Run "+compile_cmd+extra+"##[endgroup]"
            self.assertIn(head, text)
            identity = ci_details.identity("a"*40,10,2,job,"refs/heads/main")
            for bad in (text.replace(identity, "##[error]receipt failed"+extra+identity),
                        text.replace(identity, identity+extra+"##[group]Run alternative"+extra+"##[endgroup]"),
                        text.replace("Complete job name: ", "##[error]checkout failed"+extra+"Complete job name: "),
                        text.replace(head, head+extra+marker), text.replace(marker, marker+extra+group),
                        text.replace(marker, marker+extra+"##[group]Run unknown"+extra+"##[endgroup]"),
                        text.replace(marker, "private"), text.replace("attempt 2","attempt 1"),
                        text.replace(stamp+" "+marker, "2025-01-01T00:00:00Z "+marker),
                        text.replace(marker, marker+"\n"+stamp+" "+marker),
                        text.replace("swiftc -typecheck", "echo swiftc -typecheck"),
                        text.replace("##[endgroup]", "##[error]private"),
                        text.replace(assurance.SWIFT_PASS["finish"], assurance.SWIFT_PASS["secure"])):
                ok, note = check(bad)
                self.assertFalse(ok)
                self.assertNotIn("private", note)
            steps[1]["conclusion"] = "skipped"
            ok, note = check(text)
            self.assertFalse(ok)
            self.assertIn("7/8", note)
            self.assertIn("skipped 1", note)
            steps[1]["conclusion"] = "success"
            steps[-2]["status"] = "in_progress"
            ok, note = check(text)
            self.assertFalse(ok)
            self.assertIn("4/5", note)


class MigrationAndRules(unittest.TestCase):
    def test_fresh_decisions_cannot_move_between_clauses(self):
        from copy import deepcopy
        def record(tag):
            rules = {k: dict(source=delivery.POLICIES[k][0], mode="inherit", scope="demo", evidence=tag+k)
                     for k in ("DS-01", "DS-02", "RT-03", "RT-04")}
            for key in ("RT-03", "RT-04"):
                rules[key].update(mode="exception", reviewed=tag*40, protection="guard", reason="legacy",
                                  approval=tag+"decision"+key, expires="2050-01-01", exit="migrate")
            return dict(revision=tag*40, lock_sha256="e"*64, bin="demo", rules=rules)
        a, b = record("a"), record("b")
        current = deepcopy(a)
        current["rules"]["DS-02"]["evidence"] = "batch"
        for key in ("RT-03", "RT-04"):
            current["rules"][key].update(evidence="batch", approval="joint-review")
        delivery.upgrade(a, a)
        delivery.upgrade(a, b)
        delivery.check_rollback(a, current, previous=b)
        for key, field in (("DS-02", "evidence"), ("RT-03", "evidence"), ("RT-03", "approval")):
            for prior in (a, b):
                bad = deepcopy(current)
                bad["rules"][key][field] = prior["rules"]["RT-04"][field]
                with self.subTest(key=key, field=field, prior=prior["revision"]), self.assertRaises(ValueError):
                    delivery.check_rollback(a, bad, previous=b)
            changed = deepcopy(b)
            changed["rules"][key][field] = a["rules"]["RT-04"][field]
            with self.subTest(key=key, field=field), self.assertRaises(ValueError):
                delivery.upgrade(a, changed)
        # Same product and framework. A changed identifier still cannot be borrowed.
        for key, field in (("DS-02", "evidence"), ("RT-03", "evidence"), ("RT-03", "approval")):
            for old_field in ("evidence", "approval"):
                moved = deepcopy(a)
                moved["rules"][key][field] = a["rules"]["RT-04"][old_field]
                with self.subTest(key=key, field=field, old_field=old_field), self.assertRaises(ValueError):
                    delivery.upgrade(a, moved)
        renewed = deepcopy(a)
        renewed["rules"]["RT-03"]["approval"] = "new-decision"
        with self.assertRaises(ValueError):
            delivery.upgrade(a, renewed)
        renewed["rules"]["RT-03"]["evidence"] = "new-check"
        delivery.upgrade(a, renewed)
        updated = deepcopy(a)
        updated["rules"]["RT-03"]["evidence"] = "supplement"
        delivery.upgrade(a, updated)
        closed = deepcopy(a)
        closed["rules"]["RT-03"] = dict(source="runtime-safety.md", mode="inherit", scope="demo",
                                        evidence=a["rules"]["DS-01"]["evidence"])
        with self.assertRaises(ValueError):
            delivery.upgrade(a, closed)
        just_added = deepcopy(a)
        del just_added["rules"]["RT-03"]
        wrong = deepcopy(a)
        wrong["rules"]["RT-03"]["approval"] = a["rules"]["RT-04"]["approval"]
        with self.assertRaises(ValueError):
            delivery.upgrade(just_added, wrong)

    def test_release_profile_changes(self):
        path = "Cargo.toml"
        old = '[profile.release]\nopt-level = "s"\nlto = true\ncodegen-units = 1\npanic = "abort"'
        new = '[profile.release]\nopt-level = "z"\nlto = "thin"\ncodegen-units = 4'
        def delta(a, b):
            with patch.object(delivery, "manifest_at", side_effect=[a, b]):
                return delivery.review_scope([path], "a", "b")["release_profiles"]
        self.assertEqual(delta(old, new)[path], {
            "opt-level": dict(before="s", after="z"), "lto": dict(before=True, after="thin"),
            "codegen-units": dict(before=1, after=4), "panic": dict(before="abort", after=None)})
        self.assertEqual(delta(old, old), {})
        self.assertEqual(delta(None, old)[path]["lto"], dict(before=None, after=True))
        self.assertIsNone(delta(old, None)[path]["opt-level"]["after"])
        self.assertNotIn("private", str(delta(old, old.replace('"s"', '"/private/value"'))))

    def test_custom_build_profiles(self):
        path = "devices/firmware/fr8029dp-bringup/Cargo.toml"

        def delta(old, new):
            with patch.object(delivery, "manifest_at", side_effect=[old, new]):
                return delivery.review_scope([path], "a", "b")["build_profiles"].get(path, {})

        live = (assurance.ROOT/path).read_text()
        self.assertEqual(delta(live, live), {})
        self.assertEqual(delta(live, live.replace('opt-level = "z"', 'opt-level = "s"'))["gatt"]["settings"],
                         {"opt-level": dict(before="z", after="s")})
        self.assertEqual(delta(live, live.replace('"abort"', '"unwind"'))["gatt"]["settings"]["panic"]["before"], "abort")
        only_parent = delta(live, live.replace('opt-level = "s"', 'opt-level = 1'))
        self.assertEqual(set(only_parent), {"release"})
        more = live+"""
[profile.gatt.package."*"]
debug = "limited"
[profile.gatt.package.driver]
overflow-checks = true
[profile.gatt.build-override]
codegen-units = 2
[profile.small]
inherits = "gatt"
strip = "symbols"
"""
        diff = delta(live, more)
        self.assertEqual(diff["gatt"]["packages"]["*"]["debug"]["after"], "limited")
        self.assertTrue(diff["small"]["packages"]["driver"]["overflow-checks"]["after"])
        self.assertEqual(diff["small"]["build-override"]["codegen-units"]["after"], 2)
        self.assertEqual(diff["small"]["inherits"]["after"], ["release", "gatt"])
        self.assertEqual(delta(more, live)["small"]["settings"]["strip"]["after"], None)
        switch = delta(more, more.replace('inherits = "gatt"', 'inherits = "dev"'))
        self.assertEqual(switch["small"]["inherits"]["after"], ["dev"])
        self.assertNotIn("private", str(delta(more, more.replace("limited", "/private/secret")
                                              .replace("package.driver", 'package."file:///private/pkg"'))))
        for parent in ("small", "absent"):
            with self.assertRaises(ValueError):
                delta(more, more.replace('inherits = "gatt"', f'inherits = "{parent}"'))

    def test_lock_package_migration(self):
        def compare(before, after):
            with patch.object(delivery, "manifest_at", side_effect=(before, after)):
                return delivery.review_scope(["Cargo.lock"], "a", "b")["locked_packages"].get("Cargo.lock", {})

        def record(version, source="registry+private-a", checksum="a", name="sample"):
            return (f'[[package]]\nname = "{name}"\nversion = "{version}"\nsource = "{source}"\n'
                    f'checksum = "{checksum*64}"\n')

        keep = record("1.1.0")
        a, b = record("0.17.0"), record("0.17.1", checksum="b")
        result = compare(a+keep, keep+b)
        self.assertEqual(list(result), ["sample"])
        row = result["sample"]
        self.assertEqual(row["before"], [{"source": "registry", "version": "0.17.0"}])
        self.assertEqual(row["after"], [{"source": "registry", "version": "0.17.1"}])
        self.assertTrue(row["checksum_changed"])
        self.assertFalse(row["source_changed"])
        self.assertEqual(compare(a+keep, keep+a), {})
        self.assertEqual(compare(None, a)["sample"]["before"], [])
        self.assertEqual(compare(a, None)["sample"]["after"], [])
        move = compare(a, a.replace("private-a", "private-b"))
        self.assertTrue(move["sample"]["source_changed"])
        self.assertFalse(move["sample"]["checksum_changed"])
        check = compare(a, record("0.17.0", checksum="b"))
        self.assertTrue(check["sample"]["checksum_changed"])
        self.assertNotIn("private", json.dumps(move))
        self.assertNotIn("a"*64, json.dumps(result))
        git = compare(a, record("0.17.0", "git+private-c"))
        self.assertEqual(git["sample"]["after"][0]["source"], "git")
        x = a + 'dependencies=["foo"]\n'
        y = record("1.1.0", "registry+private-b", "b") + 'dependencies=["bar"]\n'
        swapped = x.replace("0.17.0", "1.1.0") + y.replace("1.1.0", "0.17.0")
        changes = compare(x+y, swapped)["sample"]
        for key in ("source_changed", "checksum_changed", "dependencies_changed"):
            self.assertTrue(changes[key])
        self.assertNotIn("private", json.dumps(changes))
        moved = x.replace("private-a", "private-b") + y.replace("private-b", "private-a")
        flags = compare(x+y, moved)["sample"]
        self.assertTrue(flags["source_changed"])
        self.assertFalse(flags["checksum_changed"])
        self.assertFalse(flags["dependencies_changed"])
        self.assertTrue(compare(a, a+'replace="sample 1.1.0"')["sample"]["dependencies_changed"])
        for bad in (a+a, "package={}", 'package=""', a+'dependencies="ab"', a+'dependencies=[1]',
                    a.replace('"'+("a"*64)+'"', 'true'), a+'replace=false'):
            with self.assertRaises(ValueError):
                compare(a, bad)

    def test_manifest_build_inputs(self):
        old = ('[package]\nedition="2021"\nrust-version="1.78"\nbuild="private-a.rs"\n'
               '[lib]\npath="private-lib.rs"\n[workspace]\nresolver="2"\n'
               '[patch."private-url"]\nsample={ path="private-dir" }\n')
        new = old.replace("2021", "2024").replace("1.78", "1.90").replace('resolver="2"', 'resolver="3"').replace("private", "secret")
        def diff(a, b):
            with patch.object(delivery, "manifest_at", side_effect=(a, b)):
                return delivery.review_scope(["Cargo.toml"], "a", "b")["build_inputs"].get("Cargo.toml", {})
        self.assertEqual(diff(old, old), {})
        changes = diff(old, new)
        self.assertEqual(set(changes), {"package.edition", "package.rust-version", "package.build",
                                        "lib.path", "workspace.resolver", "patch"})
        self.assertEqual(changes["package.edition"]["after"], "2024")
        self.assertEqual(changes["workspace.resolver"]["after"], "3")
        for term in ("private", "secret"):
            self.assertNotIn(term, json.dumps(changes))
        self.assertIn("patch", diff(old, old.replace("private-dir", "other-dir")))
        self.assertIn("package.build", diff(old, old.replace('"private-a.rs"', "false")))
        self.assertIn("lib.path", diff(None, old))
        extra = ('[package]\nworkspace="private"\ndefault-run="app"\n[lib]\nedition="2024"\n'
                 '[[bin]]\nname="app"\ntest=false')
        self.assertEqual(set(diff(extra, None)), {"package.workspace", "package.default-run", "lib.edition", "bin.app.test"})
        self.assertNotIn("private", json.dumps(diff(extra, None)))
        self.assertIn("workspace.package.edition", diff('[workspace.package]\nedition="2024"', None))

    def test_stage_history(self):
        base = assurance.ROOT/"docs"
        plan = (base/"plans/2026-12-08-embedded-rust-skills.md").read_text()
        history = (base/"standards/history.md").read_text()
        for title in ("第四十六至第四十八阶段", "第四十九至第五十一阶段", "第五十二至第五十四阶段",
                      "第五十五至第五十七阶段"):
            self.assertEqual(plan.splitlines().count("## "+title), 1)
            self.assertEqual(history.splitlines().count("## "+title), 1)
            self.assertEqual(history.count("2026-12-08-embedded-rust-skills.md#"+title+")"), 1)
        self.assertIn("b55ec3a", history)

    def test_evidence_route_changes(self):
        v = Path("docs/standards/verification.md")
        row = "| `RT-03` | 离线回放、实板验证 | `make power-replay` | 原判据 |"
        heading = "## 条款验收方式\n"
        def compare(old, new):
            return delivery.evidence_changes([(v, old)], [(v, new)])
        original = heading+row
        for field, a, b in (("methods", "离线回放、实板验证", "源码评审"),
                            ("entry", "make power-replay", "make old-check"), ("criterion", "原判据", "新判据")):
            result = compare(original, original.replace(a, b))
            self.assertEqual(result[field], ["RT-03"])
            self.assertEqual(sum(map(len, result.values())), 1)
        self.assertEqual(compare("", original)["added"], ["RT-03"])
        self.assertEqual(compare(original, "")["removed"], ["RT-03"])
        self.assertFalse(any(compare(original, original.replace("离线回放、实板验证", "实板验证、离线回放")).values()))
        with self.assertRaises(ValueError):
            compare(original, original+"\n"+row)
        docs = [[(v, original)], [(v, original.replace("原判据", "新判据"))]]
        with patch.object(delivery, "policy_documents", side_effect=docs), \
                patch.object(subprocess, "check_output", return_value=b""), patch("builtins.print") as emit:
            delivery.compare_policies("a", "b")
        report = json.loads(emit.call_args.args[0])
        self.assertEqual(report["review"]["evidence_routes"]["criterion"], ["RT-03"])
        self.assertNotIn("新判据", str(report))

    def test_strengthening_requires_its_own_evidence(self):
        from copy import deepcopy
        old = dict(revision="a"*40, bin="demo", lock_sha256="b"*64,
                   rules={k: dict(source=delivery.POLICIES[k][0], mode="inherit", scope="demo", evidence="prior")
                          for k in ("DS-01", "DS-02", "RT-03")})
        new = deepcopy(old)
        new["rules"]["RT-03"].update(mode="strengthen", constraint="idle-proof")
        with self.assertRaises(ValueError):
            delivery.upgrade(old, new)
        new["rules"]["RT-03"]["evidence"] = "new-proof"
        delivery.upgrade(old, new)
        delivery.upgrade(new, deepcopy(new))
        with self.assertRaises(ValueError):
            delivery.upgrade(new, old)
        with self.assertRaises(ValueError):
            delivery.upgrade(new, deepcopy(new), revised={"RT-03"})
        fresh = deepcopy(new)
        fresh["rules"]["RT-03"]["evidence"] = "updated"
        delivery.upgrade(new, fresh, revised={"RT-03"})
        old["rules"].pop("RT-03")
        delivery.upgrade(old, new)
        new["rules"]["RT-03"]["evidence"] = "prior"
        with self.assertRaises(ValueError):
            delivery.upgrade(old, new)

    def test_strengthened_rollback_checks_both_histories(self):
        from copy import deepcopy
        base = dict(revision="a"*40, bin="demo", lock_sha256="b"*64,
                    rules={k: dict(source=delivery.POLICIES[k][0], mode="inherit", scope="demo", evidence="before")
                           for k in ("DS-01", "DS-02", "RT-03")})
        for target_strong in (True, False):
            original, previous, current = (deepcopy(base) for _ in range(3))
            previous["rules"]["RT-03"]["evidence"] = "other"
            current["rules"]["DS-02"]["evidence"] = "new-decision"
            for item in (original if target_strong else previous, current):
                item["rules"]["RT-03"].update(mode="strengthen", constraint="idle-proof")
            if target_strong:
                previous["rules"]["RT-03"].update(mode="exception", reason="legacy", protection="idle",
                    approval="approval", reviewed=previous["revision"], expires="2050-01-01", exit="migrate")
            delivery.upgrade(original, previous)
            for prior in ("before", "other"):
                current["rules"]["RT-03"]["evidence"] = prior
                with self.assertRaises(ValueError):
                    delivery.check_rollback(original, current, previous=previous)
            current["rules"]["RT-03"]["evidence"] = "new-proof"
            delivery.check_rollback(original, current, previous=previous)

    def test_private_sources_and_target_moves(self):
        name = "Cargo.toml"
        old = ('[dependencies]\nbus="1"\n[build-dependencies]\nhelper={git="https://private.test/repo", rev="old"}\n'
               '[target.\'cfg(unix)\'.dependencies]\nsensor={path="/private/bus"}\n'
               '[[bin]]\nname="demo"\npath="src/main.rs"\n')
        new = old.replace('"1"', '"2"').replace('"old"', '"new"').replace('"/private/bus"', '"/private/two"').replace("src/main", "src/recovery")
        with patch.object(delivery, "manifest_at", side_effect=[old, new]):
            review = delivery.review_scope([name], "old", "new")
        changes = review["dependency_inputs"][name]
        self.assertEqual(changes["dependencies.bus"]["after"]["version"], "2")
        self.assertEqual(changes["build-dependencies.helper"]["after"]["source"], "git")
        self.assertTrue(changes["target.cfg(unix).dependencies.sensor"]["source_changed"])
        self.assertEqual(review["entry_paths"][name], ["bin.demo"])
        for secret in ("private", "src/", "https://", "recovery"):
            self.assertNotIn(secret, json.dumps(review))
        with patch.object(delivery, "manifest_at", side_effect=[old, old.replace('bus="1"', 'bus={version="1"}')]):
            self.assertFalse(delivery.review_scope([name], "old", "new")["dependency_inputs"])

        alias = '[dev-dependencies]\nhelper = {package="driver_a",version="1"}'
        with patch.object(delivery, "manifest_at", side_effect=[alias, alias.replace("driver_a", "driver_b")]):
            changes = delivery.review_scope([name], "base", "new")["dependency_inputs"][name]
        self.assertTrue(changes["dev-dependencies.helper"]["package_changed"])

    def test_link_changes_keep_normative_text(self):
        old = "**DS-01 必须** [rules](old.md) and `[stable](a)`"
        def delta(new):
            return delivery.policy_changes([(Path("doc.md"), old)], [(Path("doc.md"), new)])
        links = old.replace("old.md", "new.md#intro")
        self.assertEqual(delta(links)["links"], ["DS-01"])
        self.assertEqual(delta(links)["text"], [])
        self.assertEqual(delta(links.replace("rules", "terms"))["text"], ["DS-01"])
        self.assertEqual(delta(old.replace("(a)", "(b)"))["text"], ["DS-01"])
        self.assertEqual(delta(links.replace("必须", "建议"))["level"], ["DS-01"])
        old = "**DS-01 必须** [sample]<!-- separator -->(a)"
        self.assertEqual(delta(old.replace("(a)", "(b)"))["text"], ["DS-01"])
        old = "**DS-01 必须** ``literal ` [sample](a)``"
        self.assertEqual(delta(old.replace("(a)", "(b)"))["text"], ["DS-01"])
        for ticks in ("``", "```"):
            old = f"**DS-01 必须** {ticks}[sample](a){ticks}"
            self.assertEqual(delta(old.replace("(a)", "(b)"))["text"], ["DS-01"])
            self.assertEqual(delta(old.replace("(a)", "(b)"))["links"], [])

    def test_build_edges_and_entry_points(self):
        name = "devices/firmware/demo/Cargo.toml"
        old = """[dependencies]
gen = "1"
[build-dependencies]
gen = { features = ["setup"], path = "/private/build" }
[target.'cfg(unix)'.build-dependencies]
gen = { workspace = true, default-features = false }
[[bin]]
name = "boot"
required-features = ["log"]
[[example]]
name = "boot"
"""
        new = old.replace("setup", "port").replace("false", "true").replace("log", "timer")
        with patch.object(delivery, "manifest_at", side_effect=[old, new]):
            report = delivery.review_scope([name], "base", "new")
        edges = report["forwarding"][name]
        self.assertEqual(set(edges["dependencies"]), {"build-dependencies.gen", "target.cfg(unix).build-dependencies.gen"})
        self.assertEqual(edges["dependencies"]["build-dependencies.gen"]["before"]["features"], ["setup"])
        self.assertEqual(report["entries"][name], {"bin.boot": dict(before=["log"], after=["timer"])})
        self.assertNotIn("/private", json.dumps(report))
        self.assertEqual(set(edges["default_dependencies"]), set(edges["dependencies"]))
        for kind in ("test", "bench"):
            entry = f'[[{kind}]]\nname = "bus"\nrequired-features = ["i2c","spi"]\n'
            with patch.object(delivery, "manifest_at", side_effect=[entry, entry.replace('"i2c","spi"', '"spi","i2c"')]):
                self.assertFalse(delivery.review_scope([name], "base", "new")["entries"])
            with patch.object(delivery, "manifest_at", side_effect=[entry, entry.replace('"i2c",', '')]):
                self.assertEqual(delivery.review_scope([name], "base", "new")["entries"][name][kind+".bus"]["after"], ["spi"])
        with patch.object(delivery, "manifest_at", side_effect=[old, None]):
            removed = delivery.review_scope([name], "base", "new")["entries"][name]
        self.assertIsNone(removed["example.boot"]["after"])
        with patch.object(delivery, "manifest_at", side_effect=[None, new]):
            self.assertEqual(delivery.review_scope([name], "base", "new")["entries"][name]["example.boot"]["after"], [])
        with patch.object(delivery, "manifest_at", side_effect=[old, old.replace("log", "timer")]):
            self.assertIn(name, delivery.review_scope([name], "base", "new")["entries"])

    def test_policy_evidence_routes(self):
        text = (assurance.ROOT/"docs/standards/verification.md").read_text()
        mapping = delivery.evidence_routes(text)
        self.assertEqual(set(mapping), set(delivery.POLICIES))
        self.assertEqual(len(mapping), 34)
        sample = next(line for line in text.splitlines() if line.startswith("| `RT-03` |"))
        for row in (sample.rsplit("|", 2)[0]+"| <!-- hidden --> |", sample.replace("make power-replay", "make cache-prune"),
                    sample.replace("离线回放、实板验证", "自动检查"),
                    sample.replace("make power-replay", "make assurance"), "", sample+"\n"+sample, sample.replace("RT-03", "RT-80"), "| `RT-03` | 任意 | test |",
                    "| `RT-03` | 自动 | |", "<!-- "+sample+" -->", "~~~\n"+sample+"\n~~~"):
            with self.subTest(row=row), self.assertRaises(ValueError):
                delivery.evidence_routes(text.replace(sample, row))

    def test_policy_inventory(self):
        docs = [(p, p.read_text()) for p in (assurance.ROOT/"docs/standards").glob("*.md")]
        delivery.verify_policies(docs)
        for bad in ("RT-9 必须", "RT-09 必需", "RT-09 建议", "RT-09", "RT-10 必须"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                delivery.verify_policies([(p, t.replace("RT-09 必须", bad)) for p, t in docs])
        import re
        for blank in ("| RT-03 必须 | | |", "| RT-03 必须 | <!-- hidden --> | proof |"):
            with self.assertRaises(ValueError):
                delivery.verify_policies([(p, re.sub(r"^\| RT-03 .*", blank, t, flags=re.M)) for p, t in docs])
        for line in ("##  RT-03 必须", "  - **RT-03 必须** again", "|RT-10 必须|x|y|", "### RT-10 必须"):
            with self.subTest(line=line), self.assertRaises(ValueError):
                delivery.verify_policies(docs + [(Path("demo.md"), line)])
        for extra in ("RT-09 必须", "RT-10 必须", "RT-010 必须", "RT-1 必须"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                delivery.verify_policies(docs + [(Path("demo.md"), "**"+extra+"** new")])
        delivery.verify_policies(docs + [(Path("demo.md"), "~~~\n**RT-10 必须**\n~~~")])
        delivery.verify_policies(docs + [(Path("demo.md"), "**XX-01 必须** new")],
                                 delivery.POLICIES | {"XX-01": ("demo.md", "必须")})

    def test_local_outcomes_and_skips(self):
        from scripts import acceptance_report as ar, python_cases as pc
        from scripts.tests.test_verification import local_evidence
        details = local_evidence()
        self.assertIn("Local Python", ar.local_details(details)[-1])
        for change in (dict(tools={"bad": "path"}), dict(deferred=["unknown"]), dict(python={}),
                       dict(python=dict(required=2, passed=1, skipped=[]))):
            with self.assertRaises(ValueError):
                ar.local_details(details | change)
        for required, skipped in ((len(pc.REQUIRED), []), (len(pc.REQUIRED)+2, [pc.SECRET_CASE])):
            with self.assertRaises(ValueError):
                ar.local_details(details | dict(python=dict(required=required, passed=90, skipped=skipped, allowed=skipped)))
        lines = ["Ran 4 tests in 1s", "", "OK (skipped=1)",
                 f"Python cases: 3 passed, 2 required, 1 deferred {[pc.TCL_CASE]}"]
        with patch.object(pc, "inventory", return_value=({"a", "b"}, {pc.TCL_CASE})):
            self.assertEqual(pc.summary(lines, True, ci=False)["skipped"], [pc.TCL_CASE])
            for invalid in (lines[:-1], lines+lines, lines[:-1]+[lines[-1].replace(pc.TCL_CASE, "x")]):
                with self.assertRaises(ValueError):
                    pc.summary(invalid, True, ci=False)

    def test_live_guides_link_to_tasks(self):
        paths = [*assurance.ROOT.glob(".agents/skills/*/SKILL.md"),
                 *(assurance.ROOT/"docs/standards").glob("*.md")]
        for path in paths:
            self.assertNotIn("README.md#第", path.read_text(), path.name)
            if path.name == "SKILL.md":
                self.assertNotIn("standards/README.md#", path.read_text())
        guides = assurance.ROOT/".agents/skills"
        for name, target in (("sdk-adapter", "原厂头文件离线核对"), ("architecture", "架构与执行回执"),
                             ("module-manager", "离线验收入口"), ("verification", "设备配置矩阵"),
                             ("port-contract", "契约与回放"), ("no-std", "主机工具与电源回放"),
                             ("ota-recovery", "升级与产品交付")):
            self.assertIn("standards/verification.md#"+target, (guides/("embedded-"+name)/"SKILL.md").read_text())
