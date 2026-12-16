"""Prune only inactive rustc session data in known build profiles."""
import os
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build_cache


class CacheTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.profile = self.root / "target/debug"
        self.unit = self.profile / "incremental/demo-0123456789abc"
        self.session = self.unit / "s-0123456789-0123456-0123456789abcdefghijklmno"
        self.session.mkdir(parents=True)
        self.lock = self.profile / ".cargo-build-lock"
        self.lock.touch()
        self.graph = self.session / "dep-graph.bin"
        self.graph.write_bytes(b"RSICdata")
        self.other = self.root / "target/acceptance/firmware.bin"
        self.other.parent.mkdir()
        self.other.write_bytes(b"keep")
        for path in self.unit, self.session, self.graph:
            old = time.time() - 8 * 86400
            os.utime(path, (old, old))

    def prune(self):
        build_cache.prune(self.root, build_cache.preview(self.root))

    def test_preview_counts_only_final_links(self):
        alias = self.root / "target/retained.bin"
        self.graph.write_bytes(b"RSIC" + bytes(8192))
        os.utime(self.graph, (1, 1))
        os.link(self.graph, alias)
        self.assertEqual(build_cache.reclaimable_bytes([self.graph.stat()]), 0)
        self.assertEqual(build_cache.reclaimable_bytes([self.graph.stat(), alias.stat()]),
                         self.graph.stat().st_blocks * 512)
        self.prune()
        self.assertFalse(self.graph.exists())
        self.assertEqual(alias.read_bytes(), b"RSIC" + bytes(8192))

    def test_preview_apply_and_retry(self):
        plan = build_cache.preview(self.root)
        self.assertTrue(self.graph.exists())
        build_cache.prune(self.root, plan)
        build_cache.prune(self.root, plan)
        self.assertFalse(self.graph.exists())
        self.assertEqual(self.other.read_bytes(), b"keep")

    def test_recent_or_unknown_files_keep_the_unit(self):
        self.graph.touch()
        self.prune()
        self.assertTrue(self.graph.exists())
        for name in ["readback.bin", "trace.log", "firmware.elf"]:
            extra = self.session / name
            extra.touch()
            for path in self.graph, self.session, extra:
                os.utime(path, (1, 1))
            self.prune()
            self.assertTrue(self.graph.exists())
            self.assertTrue(extra.exists())
            extra.unlink()

    def test_foreign_tree_and_interrupted_session_survive(self):
        outside = self.root / "target/bench/debug/incremental"
        outside.mkdir(parents=True)
        (outside / "snapshot.bin").write_bytes(b"keep")
        partial = self.session / "dep-graph.part.bin"
        partial.write_bytes(b"RSIC")
        for path in partial, self.session:
            os.utime(path, (1, 1))
        self.prune()
        self.assertEqual(partial.read_bytes(), b"RSIC")
        self.assertEqual((outside / "snapshot.bin").read_bytes(), b"keep")

    def test_linked_profile_is_never_followed(self):
        original = self.root / "outside"
        self.profile.rename(original)
        self.profile.symlink_to(original, target_is_directory=True)
        self.prune()
        self.assertTrue(self.graph.exists())

    def test_mismatched_file_signature(self):
        self.graph.write_bytes(b"evidence")
        os.utime(self.graph, (1, 1))
        self.prune()
        self.assertTrue(self.graph.exists())

    def test_symlinked_output_and_session_are_untouched(self):
        alias = self.root / "devices/target"
        alias.parent.mkdir()
        alias.symlink_to(self.root / "target", target_is_directory=True)
        self.graph.unlink()
        self.graph.symlink_to(self.other)
        os.utime(self.session, (1, 1))
        os.utime(self.graph, (1, 1), follow_symlinks=False)
        self.prune()
        self.assertTrue(self.graph.is_symlink())
        self.assertEqual(self.other.read_bytes(), b"keep")

    @unittest.skipIf(sys.platform == "win32", "Unix Cargo locks")
    def test_busy_or_missing_build_lock_skips_profile(self):
        import fcntl
        with self.lock.open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            subprocess.run([sys.executable, "-B", "-c",
                            "import build_cache, pathlib, sys; r = pathlib.Path(sys.argv[1]); build_cache.prune(r, build_cache.preview(r))",
                            str(self.root)], cwd=Path(build_cache.__file__).parent, check=True)
        self.assertTrue(self.graph.exists())
        self.lock.unlink()
        self.prune()
        self.assertTrue(self.graph.exists())

    def test_swapped_session_cannot_redirect_deletion(self):
        plan = build_cache.preview(self.root)
        foreign = self.other.parent / self.graph.name
        foreign.write_bytes(b"readback")
        original = os.unlink
        moved = self.root / "moved"
        def swap(name, **kwargs):
            if not moved.exists():
                self.session.rename(moved)
                self.session.symlink_to(self.other.parent, target_is_directory=True)
            return original(name, **kwargs)
        with mock.patch.object(os, "unlink", swap):
            build_cache.prune(self.root, plan)
        self.assertTrue(moved.exists())
        self.assertEqual(foreign.read_bytes(), b"readback")
        self.assertTrue(self.session.is_symlink())

    def test_same_name_replacement_is_not_previewed(self):
        plan = build_cache.preview(self.root)
        self.graph.rename(self.root / "original")
        self.graph.write_bytes(b"RSICdata")
        for path in self.graph, self.session:
            os.utime(path, (1, 1))
        build_cache.prune(self.root, plan)
        self.assertTrue(self.graph.exists())

    def test_busy_at_preview_does_not_enter_plan_after_unlock(self):
        import fcntl
        with self.lock.open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            plan = build_cache.preview(self.root)
        build_cache.prune(self.root, plan)
        self.assertTrue(self.graph.exists())

    def test_later_busy_lock_releases_first_before_next_profile(self):
        import fcntl
        second = self.profile / ".cargo-artifact-lock"
        other = self.root / "devices/target/debug"
        (other / "incremental").mkdir(parents=True)
        (other / ".cargo-build-lock").touch()
        original = build_cache.lock_profile
        checked = []
        def check(fd, stack):
            if os.fstat(fd).st_ino == other.stat().st_ino:
                with self.lock.open("r+") as first:
                    fcntl.flock(first, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    checked.append(True)
            original(fd, stack)
        with second.open("w+") as busy, mock.patch.object(build_cache, "lock_profile", check):
            fcntl.flock(busy, fcntl.LOCK_EX)
            build_cache.preview(self.root)
        self.assertEqual(checked, [True])

    def test_cli_requires_matching_plan_in_same_checkout(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}

        def run(*args):
            return subprocess.run([sys.executable, "-B", "scripts/build_cache.py", *args],
                                  cwd=self.root, capture_output=True, text=True, env=env)
        (self.root / "scripts").mkdir()
        shutil.copy(build_cache.__file__, self.root / "scripts")
        subprocess.run(["git", "init", "-q"], cwd=self.root, env=env, check=True)
        self.assertNotEqual(run("prune").returncode, 0)
        result = run("preview")
        self.assertEqual(result.returncode, 0, result.stderr)
        token = result.stdout.split("PLAN=")[-1].strip()
        self.assertRegex(token, r"^[a-f0-9]{64}$")
        self.assertNotEqual(run("prune", "0" * 64).returncode, 0)
        self.assertTrue(self.graph.exists())
        path = self.root / ".git/moteframe-cache-preview.json"
        saved = path.read_bytes()
        path.write_bytes(saved + b" ")
        self.assertNotEqual(run("prune", token).returncode, 0)
        self.assertTrue(self.graph.exists())
        path.write_bytes(saved)
        self.assertEqual(run("prune", token).returncode, 0)
        self.assertFalse(self.graph.exists())
        self.assertEqual(self.other.read_bytes(), b"keep")

    def test_lean_make_isolates_overrides_and_cleans_on_failure(self):
        project = Path(build_cache.__file__).parent.parent
        # Keep the actual lean recipe. Replace only the nested suite.
        mf = (project / "Makefile").read_text().split("\nfmt:")[0]
        mf = "\n".join(line for line in mf.splitlines() if not line.startswith("check:"))
        (self.root / "Makefile").write_text(mf + """
check:
	@echo "$$MOTEFRAME_CHECK_DIR" > result
	@echo "$$CARGO_TARGET_DIR" >> result
	@echo "$$CARGO_BUILD_BUILD_DIR" >> result
	@test -d "$$MOTEFRAME_CHECK_DIR"
	@touch "$$MOTEFRAME_CHECK_DIR/temporary"
	@test "$$FAIL" != yes
build:
	@:
""")
        (self.root / "scripts").mkdir()
        shutil.copy(build_cache.__file__, self.root / "scripts")
        env = {"PATH": os.environ["PATH"], "CARGO_BUILD_BUILD_DIR": str(self.other.parent)}
        subprocess.run(["git", "init", "-q"], cwd=self.root, env=env, check=True)
        for fail in ("yes", "no"):
            result = subprocess.run(["make", "check-lean", "FAIL=" + fail,
                                     "CARGO_TARGET_DIR=" + str(self.other.parent),
                                     "MOTEFRAME_CHECK_DIR=target/acceptance"],
                                    cwd=self.root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode == 0, fail == "no", result.stderr)
            out, cargo, intermediate = (self.root / "result").read_text().splitlines()
            private = (self.root / out).resolve()
            self.assertTrue(private.name.startswith("lean."))
            for path in (cargo, intermediate):
                self.assertIn(private, Path(path).resolve().parents)
            self.assertFalse(private.exists())
            self.assertEqual(list(self.other.parent.iterdir()), [self.other])
            self.assertTrue(self.graph.exists())

        preview = subprocess.check_output(["make", "cache-prune-dry"], cwd=self.root,
                                          env=env, text=True)
        plan = "PLAN=" + preview.split("PLAN=")[-1].strip()
        for fail in ("yes", "no"):
            result = subprocess.run(["make", "check-lean", "FAIL=" + fail, plan],
                                    cwd=self.root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode == 0, fail == "no", result.stderr)
            self.assertEqual(self.graph.exists(), fail == "yes")
            self.assertEqual(self.other.read_bytes(), b"keep")

    def test_lean_cleanup_does_not_remove_replacement_tree(self):
        def swap(args, **kwargs):
            if args[0] == "du":
                return
            out = self.root / args[3].split("=", 1)[1]
            out.rename(self.root / "moved")
            out.mkdir()
            (out / "readback.bin").write_bytes(b"keep")

        with mock.patch.object(subprocess, "run", swap), self.assertRaises(SystemExit):
            build_cache.lean(self.root.resolve(), "make")
        self.assertEqual(next((self.root / "target").glob("lean.*/readback.bin")).read_bytes(),
                         b"keep")

    def test_last_moment_file_swap_is_not_deleted(self):
        plan = build_cache.preview(self.root)
        original = os.rename
        def swap(src, dst, **kwargs):
            if src == self.graph.name:
                self.graph.rename(self.root / "old")
                self.graph.write_bytes(b"acceptance")
            return original(src, dst, **kwargs)
        with mock.patch.object(os, "rename", swap):
            build_cache.prune(self.root, plan)
        self.assertEqual(self.graph.read_bytes(), b"acceptance")

    def test_busy_during_apply_keeps_entire_previewed_unit(self):
        import fcntl
        plan = build_cache.preview(self.root)
        with self.lock.open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            build_cache.prune(self.root, plan)
        self.assertTrue(self.graph.exists())

    def test_lean_host_examples_only_change_child_environment(self):
        import cargo_artifacts
        with mock.patch.object(cargo_artifacts, "CHECK_OUTPUT", self.root / "target/lean.temp"):
            before = os.environ.copy()
            env = cargo_artifacts.host_environment(self.root / "build")
            self.assertEqual(env["CARGO_INCREMENTAL"], "0")
            self.assertEqual(env["CARGO_PROFILE_TEST_DEBUG"], "1")
            self.assertEqual(env["CARGO_PROFILE_DEV_DEBUG"], "1")
            self.assertEqual(env["CARGO_TARGET_DIR"], str(self.root / "build"))
            self.assertEqual(os.environ.copy(), before)
