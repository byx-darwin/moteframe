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
        log.extend(["##[group]Run python3 -B scripts/assurance.py receipts "+job, "##[endgroup]",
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
