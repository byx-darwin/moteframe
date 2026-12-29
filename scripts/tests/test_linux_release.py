"""Offline FR8029D release gates. Don't pull images or run a daemon in these tests."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import assurance, budget_compare


class LinuxRelease(unittest.TestCase):
    def test_ci_uses_offline_linker_and_separate_signer(self):
        source = (assurance.ROOT / ".github/workflows/check.yml").read_text()
        step = source.split("        id: signed\n", 1)[1].split("      - name:", 1)[0]
        fetch = source.split("        id: device_fetch\n", 1)[1].split("      - name:", 1)[0]
        self.assertEqual(fetch.count("scripts/release_linux.py prepare"), 1)
        self.assertEqual(step.count("scripts/release_linux.py budget"), 1)
        self.assertNotIn("sh build-radio.sh", step)
        self.assertNotIn(" prepare ", step)
        self.assertIn('--replay-key "$lab/public.sec1"', step)
        self.assertNotIn("test.pem", next(line for line in step.splitlines() if "release_linux.py budget" in line))
        for required in ("scripts/release_linux.py prepare", "scripts/release_linux.py budget",
                         '--replay-key "$lab/public.sec1"', 'openssl dgst -sha256 -sign "$lab/test.pem"'):
            with self.subTest(required=required), self.assertRaises(ValueError):
                assurance.workflow(source.replace(required, "echo omitted", 1))

    def test_pinned_linux_environment(self):
        path = assurance.ROOT / "scripts/release-linux.lock.json"
        self.assertTrue(path.is_file(), "no reviewed production compiler lock")
        lock = json.loads(path.read_text())
        self.assertEqual(lock["tools"], {"cargo": "1.100.1", "rustc": "1.100.1",
                                         "clang": "21.1.8", "rust-lld": "23.1.5"})
        self.assertEqual(lock["root"], "/home/runner/work/moteframe/moteframe")
        self.assertEqual(lock["platform"], "linux/amd64")
        self.assertRegex(lock["image"], r"^rust@sha256:[a-f0-9]{64}$")
        self.assertEqual(len(lock["ubuntu"]), 15)
        self.assertEqual(len(lock["target_libs"]), 6)
        self.assertEqual(sum(row["size"] for row in lock["ubuntu"].values()), 49640646)

    def test_offline_input_integrity(self):
        from scripts import release_link as link
        from scripts import release_linux as host
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            lock = folder / "lock.json"
            lock.write_text("{}")
            with self.assertRaisesRegex(ValueError, "lock"):
                link.read_lock(lock)
            item = {"size": 3, "sha256": link.digest(b"abc")}
            for data in (None, b"ab", b"xyz", b"abcd"):
                if data is not None:
                    (folder / "test.deb").write_bytes(data)
                with self.subTest(data=data), self.assertRaises(ValueError):
                    link.verify_file(folder / "test.deb", item)
            (folder / "test.deb").write_bytes(b"abc")
            link.verify_file(folder / "test.deb", item)
            (folder / "alias").symlink_to("test.deb")
            with self.assertRaises(ValueError):
                link.verify_file(folder / "alias", item)
            with patch.object(host, "download") as download, self.assertRaises(ValueError):
                host.stage_packages(folder, folder / "new")
            download.assert_not_called()

    def test_container_does_not_inherit_host_build_or_signing_state(self):
        from scripts import release_linux as host
        with patch.dict("os.environ", {"RUSTFLAGS": "-Copt-level=0", "FR29_RELEASE_PUBLIC_KEY": "/secret",
                                       "FREERTOS_CLANG": "apple", "GITHUB_TOKEN": "private"}):
            argv = host.container(Path("/private/scratch"), probe=False)
        self.assertIn("--network=none", argv)
        self.assertIn("--pull=never", argv)
        self.assertIn("--read-only", argv)
        self.assertIn("--platform=linux/amd64", argv)
        self.assertIn("--cap-drop=ALL", argv)
        self.assertIn("--security-opt=no-new-privileges", argv)
        self.assertIn(host.LOCK["image"], argv)
        for text in ("-Copt-level=0", "/secret", "apple", "GITHUB_TOKEN", "test.pem", ":/var/run/docker.sock"):
            self.assertNotIn(text, " ".join(argv))
        for mount in (x for x in argv if x.startswith("type=bind,")):
            self.assertTrue("src=/private/scratch/" in mount, mount)
            if not mount.endswith(",readonly"):
                self.assertIn("dst=/results", mount)

    def test_matrix_and_key_transitions(self):
        from scripts import release_link as link
        profiles = {f"{run}-{slot}-{role}" for run in ("bare", "freertos")
                    for slot in ("a", "b") for role in ("peripheral", "dual")}
        self.assertEqual(set(link.PROFILES), profiles)
        self.assertEqual(len(link.PROFILES), 8)
        for name in profiles:
            run, slot, role = name.split("-")
            flags = link.flags(name).split(",")
            self.assertEqual(flags[:2], ["ble-dual-role-signed" if role == "dual" else "ble-peripheral-signed",
                                          "boot-slot-" + slot])
            self.assertEqual(flags[2:], ["ble-gatt-freertos"] if run == "freertos" else [])
            self.assertEqual(link.plan(name, 2, True), [
                (name, "public", 2), ("replay/"+name+"-old", "replay", 1),
                ("replay/"+name, "replay", 2), ("repeat/"+name, "public", 2)])
            self.assertEqual(link.plan(name, 7, False), [(name, "public", 7)])

    def test_private_inputs_cannot_fall_back_to_budget_or_replay(self):
        from scripts import release_linux as host
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp)
            point = folder / "public.sec1"
            profile = "bare-a-dual"
            identity = dict(device_id="ab"*8, release_class="cd"*16, sequence=21)
            data = folder / "identity.json"
            data.write_text(json.dumps(identity))
            point.write_bytes(b"\x04"+bytes(range(64)))  # format only, OpenSSL checks the actual point
            args, keys = host.request(folder, profile)
            self.assertEqual(args["profiles"], [profile])
            self.assertEqual(set(keys), {"public"})
            with self.assertRaises(ValueError):
                host.request(folder, profile, point)
            for change in (dict(device_id="ff"*8), dict(release_class="00"*16),
                           dict(sequence=True), dict(sequence=0), dict(sequence=2**32), dict(extra=True),
                           dict(device_id=budget_compare.SIGNED_DEVICE.hex()),
                           dict(release_class=budget_compare.SIGNED_CLASS.hex())):
                data.write_text(json.dumps(dict(identity, **change)))
                with self.subTest(change=change), self.assertRaises(ValueError):
                    host.request(folder, profile)
            data.write_text(json.dumps(identity))
            for invalid in (b"not a public key", b"\x03"+bytes(64), budget_compare.SIGNED_KEY):
                point.write_bytes(invalid)
                for case in ((folder, profile, None), (None, None, point)):
                    with self.subTest(invalid=invalid[:1]), self.assertRaises(ValueError):
                        host.request(*case)

    def test_ledger_checks_revision_inputs_profile_hash_and_load(self):
        from scripts import acceptance, release_linux as host
        from scripts.tests.test_verification import budget_lines
        from copy import deepcopy
        groups = {key: [] for key in acceptance.MATRIX}
        for line in budget_lines():
            row = json.loads(line.removeprefix(acceptance.BUDGET_PREFIX))["image"]
            groups[row["group"]].append(row)
        rev = "a"*40
        tools = {name: host.LOCK["tools"].copy() for name in groups}
        producers = {name: dict(host=host.LOCK["host"], tools=tools[name]) for name in groups}
        producers["signed"]["signed_inputs"] = budget_compare.signed_inputs()
        ledger = dict(schema=4, revision=rev, run=2, attempt=1, tools=tools, tool_differences={},
                      groups=groups, producers=producers)
        rows = host.baseline(ledger, rev)
        self.assertEqual(len(rows), 8)
        host.compare(rows, dict(reversed(list(rows.items()))))
        for damaged in (dict(ledger, schema=3), dict(ledger, revision="b"*40)):
            with self.assertRaises(ValueError):
                host.baseline(damaged, rev)
        for what in ("wrong key", "tool", "missing group", "duplicate"):
            bad = deepcopy(ledger)
            if what == "wrong key":
                bad["producers"]["signed"]["signed_inputs"]["public_sha256"] = "0"*64
            elif what == "tool":
                bad["producers"]["signed"]["tools"]["clang"] = "21.0.0"
            elif what == "duplicate":
                bad["groups"]["signed"][0] = bad["groups"]["signed"][1]
            else:
                del bad["groups"]["mh"]
            with self.subTest(what=what), self.assertRaises(ValueError):
                host.baseline(bad, rev)
        for what in ("missing", "extra", "digest", "load", "swapped"):
            bad = rows.copy()
            first, other = list(bad)[:2]
            sha, size = bad[first]
            if what == "missing":
                del bad[first]
            elif what == "extra":
                bad["extra"] = bad[first]
            elif what == "swapped":
                bad[first], bad[other] = bad[other], bad[first]
            elif what == "digest":
                bad[first] = ("0"*64, size)
            else:
                bad[first] = (sha, size+4)
            with self.subTest(what=what), self.assertRaises(ValueError):
                host.compare(rows, bad)

    def test_signed_repeat_must_be_an_independent_link(self):
        from scripts import release_linux as host
        import os
        name = "bare-b-peripheral"
        inputs = dict(profiles=[name], sequence=2, replay=True)
        keys = {"public": b"fixture", "replay": b"separate"}
        for case in ("missing", "aliased", "changed", "valid"):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as folder:
                work = Path(folder)
                raw = work/"results"
                (raw/"repeat").mkdir(parents=True)
                (raw/"replay").mkdir()
                (raw/"tools.json").write_text(json.dumps(host.LOCK["tools"]))
                original = raw/(name+".elf")
                original.write_bytes(b"independent")
                (raw/"replay"/original.name).write_bytes(b"new")
                (raw/"replay"/(name+"-old.elf")).write_bytes(b"old")
                repeated = raw/"repeat"/original.name
                if case == "aliased":
                    os.link(original, repeated)
                if case in ("changed", "valid"):
                    repeated.write_bytes(original.read_bytes() if case == "valid" else b"changed")
                with patch.object(host, "unpack", return_value=(b"payload", b"manifest")) as unpack:
                    if case != "valid":
                        with self.assertRaises(ValueError):
                            host.collect(work, inputs, keys)
                    else:
                        self.assertEqual(set(host.collect(work, inputs, keys)), {name})
                        self.assertEqual([c.args[3:] for c in unpack.call_args_list],
                                         [(b"fixture", 2), (b"separate", 1), (b"separate", 2), (b"fixture", 2)])

    def test_wrong_revision_or_dirty_source_blocks_before_build(self):
        from scripts import release_linux as host
        rev = "a"*40
        for observed, status in (("b"*40, ""), (rev, " M devices/Cargo.lock")):
            with patch.dict("os.environ", {"GITHUB_SHA": rev}), \
                    patch.object(host, "text", side_effect=[observed, status]), self.assertRaises(ValueError):
                host.revision()

    def test_only_local_docker_and_private_new_output(self):
        from scripts import release_linux as host
        with patch.dict("os.environ", {"DOCKER_HOST": "tcp://untrusted", "DOCKER_CONTEXT": ""}):
            with self.assertRaises(ValueError):
                host.local_docker()
        with tempfile.TemporaryDirectory() as tmp, patch.object(host, "revision", return_value="a"*40), \
                patch.object(host, "local_docker", return_value=["docker"]), patch.object(host, "stage_tools") as stage:
            external = Path(tmp)
            with self.assertRaises(ValueError):
                host.build(external, external)
            with self.assertRaises(ValueError):
                host.build(external, host.ROOT/"target/unsafe-output", identity=external, profile="bare-a-dual")
            stage.assert_not_called()

    def test_vendor_and_source_configuration_are_independently_pinned(self):
        from scripts import release_link as link
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            vendor = root/"vendor"
            crate = vendor/"trouble-host-0.1.0"/"src"
            crate.mkdir(parents=True)
            src = crate/"lib.rs"
            config = root/"config.toml"
            src.write_bytes(b"// original")
            config.write_bytes(b"directory = '/vendor'")
            hashes = {"vendor_sha256": link.vendor_digest(vendor),
                      "config_sha256": link.digest(config.read_bytes())}
            with patch.dict(link.LOCK, hashes):
                link.verify_vendor(vendor, config)
                for item in (src, config):
                    clean = item.read_bytes()
                    item.write_bytes(clean+b" ")
                    with self.assertRaisesRegex(ValueError, "vendor"):
                        link.verify_vendor(vendor, config)
                    item.write_bytes(clean)
                (vendor/"alias").symlink_to(crate, target_is_directory=True)
                with self.assertRaisesRegex(ValueError, "vendor"):
                    link.verify_vendor(vendor, config)

    def test_host_tools_reject_overrides_and_lazy_downloads(self):
        from scripts import release_linux as host
        import subprocess
        hostile = dict(GIT_WORK_TREE="/other", GIT_DIR="/other", GIT_INDEX_FILE="/other",
                       GIT_OBJECT_DIRECTORY="/other", GIT_CONFIG_GLOBAL="/other", GIT_CONFIG_COUNT="8",
                       RUSTUP_TOOLCHAIN="nightly", RUSTC_WRAPPER="other", RUSTUP_AUTO_INSTALL="1")
        with patch.dict("os.environ", hostile):
            for command in (("rustc", "--print", "sysroot"), ("git", "rev-parse", "HEAD")):
                with patch.object(subprocess, "check_output", side_effect=subprocess.CalledProcessError(1, command)) as run:
                    with self.assertRaises(subprocess.CalledProcessError):
                        host.text(*command)
                    env = run.call_args.kwargs["env"]
                    for key, val in hostile.items():
                        self.assertNotEqual(env.get(key), val)
                    self.assertEqual(env["GIT_ALLOW_PROTOCOL"], "file")
                    self.assertEqual(env["GIT_NO_LAZY_FETCH"], "1")
                    self.assertEqual(env["RUSTUP_AUTO_INSTALL"], "0")
                    self.assertEqual(env["RUSTUP_TOOLCHAIN"], host.LOCK["tools"]["rustc"])
                    self.assertEqual(run.call_args.kwargs["stderr"], subprocess.PIPE)

    def test_candidate_requires_the_checked_in_driver(self):
        from scripts import release_linux as host
        rev = "a"*40
        with patch.dict("os.environ", {"GITHUB_SHA": rev}), \
                patch.object(host, "text", side_effect=[rev, " M scripts/release_link.py"]) as call, \
                self.assertRaisesRegex(ValueError, "dirty"):
            host.revision(candidate=True)
        self.assertIn("scripts", call.call_args.args)

    def test_external_directories_follow_existing_ancestors(self):
        from scripts import release_linux as host
        with tempfile.TemporaryDirectory() as tmp:
            outside = Path(tmp)
            alias = outside/"via-link"
            alias.symlink_to(host.ROOT, target_is_directory=True)
            self.assertTrue(host.in_checkout(alias/"target"/"new"))
            self.assertFalse(host.in_checkout(outside/"new"))
            # Model two names for one directory on a case-insensitive filesystem.
            with patch.object(Path, "samefile", lambda p, other: p == outside.resolve() and other == host.ROOT):
                self.assertTrue(host.in_checkout(outside/"another-new-output"))

    def test_publish_never_exposes_a_partial_candidate(self):
        from scripts import release_linux as host
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            staged, out = folder/"checked", folder/"out"
            staged.mkdir()
            (staged/"file").write_bytes(b"all")
            with patch.object(host.json, "dump", side_effect=OSError("disk full")), self.assertRaises(OSError):
                host.export(staged, out, {})
            self.assertFalse(out.exists())
            (staged/"report.json").unlink(missing_ok=True)
            out.mkdir()
            (out/"existing").write_bytes(b"preserve")
            with self.assertRaises(FileExistsError):
                host.export(staged, out, {})
            self.assertEqual((out/"existing").read_bytes(), b"preserve")
            host.export(staged, folder/"ok", dict(checked=True))
            self.assertEqual(json.loads((folder/"ok/report.json").read_bytes()), dict(checked=True))
            self.assertEqual((folder/"ok/file").read_bytes(), b"all")

    def test_docker_timeout_only_stops_the_owned_container(self):
        from scripts import release_linux as host
        import subprocess
        for token in ("b"*64, "alias", ""):
            with self.subTest(token=token), tempfile.TemporaryDirectory() as temp:
                def run(args, **kwargs):
                    if "run" in args:
                        self.assertEqual(kwargs["stderr"], subprocess.PIPE)
                        if token:
                            Path(args[args.index("--cidfile")+1]).write_text(token)
                        raise subprocess.TimeoutExpired(args, 1)
                    return subprocess.CompletedProcess(args, 0, b"", b"")
                with patch.object(subprocess, "run", side_effect=run) as calls, \
                        patch("sys.stderr"), self.assertRaises(subprocess.TimeoutExpired):
                    host.run_container(["docker"], ["run", "--rm", "image"], Path(temp), timeout=1)
                self.assertEqual(calls.call_count, 2 if len(token) == 64 else 1)
                if len(token) == 64:
                    self.assertEqual(calls.call_args.args[0], ["docker", "rm", "-f", token])

    def test_ci_receipt_requires_its_own_run_and_attempt(self):
        from scripts import release_link as link
        context = ["a"*40, "21", "1"]
        rows = {"example": ("b"*64, 10)}
        line = link.proof(context, rows)
        for other in ([context[0], "21", "2"], [context[0], "22", "1"]):
            self.assertNotEqual(line, link.proof(other, rows))

    def test_candidate_checks_bytes_even_when_git_status_is_clean(self):
        from scripts import release_linux as host
        import subprocess
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp).resolve()

            def git(*args):
                return subprocess.check_output(["git", "-c", "user.name=Fixture",
                    "-c", "user.email=test@example.invalid", *args], text=True,
                    env=host.offline_env(), cwd=repo).strip()

            git("init", "-q", "--template=")
            path = "scripts/tool.py"
            tool = repo/path
            tool.parent.mkdir()
            tool.write_bytes(b"# reviewed")
            git("add", path)
            git("commit", "-qm", "fixture")
            rev = git("rev-parse", "HEAD")
            git("update-index", "--assume-unchanged", path)
            with patch.object(host, "ROOT", repo), patch.object(host, "DRIVERS", (path,)):
                digest = host.driver_digest(rev)
                tool.write_bytes(b"# modified")
                self.assertEqual(git("status", "--porcelain"), "")
                self.assertNotEqual(host.driver_digest(), digest)
                with self.assertRaisesRegex(ValueError, "uncommitted"):
                    host.driver_digest(rev)
                tool.unlink()
                (repo/"other").write_bytes(b"# reviewed")
                tool.symlink_to("../other")
                with self.assertRaisesRegex(ValueError, "redirected"):
                    host.driver_digest(rev)

    def test_uncertain_container_cleanup_reports_a_redacted_failure(self):
        from scripts import release_linux as host
        from contextlib import redirect_stderr
        import io
        import subprocess
        with tempfile.TemporaryDirectory() as tmp:
            token = "a"*64

            def run(args, **kwargs):
                if "run" in args:
                    Path(args[args.index("--cidfile")+1]).write_text(token)
                    raise subprocess.TimeoutExpired(args, 1)
                return subprocess.CompletedProcess(args, 1, b"", b"private daemon path")

            stderr = io.StringIO()
            with patch.object(subprocess, "run", side_effect=run), redirect_stderr(stderr), \
                    self.assertRaises(subprocess.TimeoutExpired):
                host.run_container(["docker"], ["run", "--rm", "image"], Path(tmp), timeout=1)
            self.assertIn("error: could not confirm container cleanup", stderr.getvalue())
            for secret in (token, tmp, "private daemon"):
                self.assertNotIn(secret, stderr.getvalue())
