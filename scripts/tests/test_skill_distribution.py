"""Exercise the public offline skill consumer with a standalone synthetic product."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from scripts import check_skills, delivery, skill_distribution as dist, skill_host_probe as host

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "scripts/skill_distribution.py"
GUIDE = "embedded-architecture"
SECOND = "embedded-verification"


def cli(*args, env=None):
    return subprocess.run([sys.executable, "-B", str(TOOL), *args], cwd=ROOT, env=env,
                          text=True, capture_output=True, timeout=90)


class Distribution(unittest.TestCase):
    def assert_lock(self, original, base, checkout, rev):
        self.assertNotIn(str(base).encode(), original)
        record = json.loads(original)
        self.assertEqual(record["revision"], rev)
        self.assertEqual(record["repository"], "https://github.com/byx-darwin/moteframe")
        manifest = (checkout / check_skills.LOCK).read_bytes()
        self.assertEqual(record["lock_sha256"], hashlib.sha256(manifest).hexdigest())
        self.assertEqual(record["skills"], json.loads(manifest)["sha256"])
        self.assertEqual(len(record["skills"]), 18)
        return record["skills"]

    def assert_links(self, names, folder, checkout):
        for name in names:
            link = folder / name
            self.assertFalse(os.path.isabs(os.readlink(link)))
            path = (link / "SKILL.md").resolve(strict=True)
            self.assertEqual(path, checkout / check_skills.GUIDES / name / "SKILL.md")
            check_skills.check_links(checkout, path, path.read_text())

    def test_offline_product(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder).resolve()
            product = base / "sample"
            project = product / ".agents/skills/local-guide"
            project.mkdir(parents=True)
            local = project / "SKILL.md"
            local.write_text("---\nname: local-guide\ndescription: Keep local policy.\n---\n")
            index = product / "AGENTS.md"
            index.write_text("Local instructions\n")
            checkout = base / "external source"
            rev = delivery.git_output(ROOT, "rev-parse", "HEAD").strip()
            args = ["--checkout", checkout, "--rev", rev]
            result = cli("checkout", *args, "--source", ROOT)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue((checkout / ".git").is_dir())
            self.assertEqual(delivery.git_output(checkout, "rev-parse", "--abbrev-ref", "HEAD"), "HEAD\n")
            args.extend(["--product", product])
            lock = product / ".agents/skills.lock"
            env = dict(os.environ, GIT_DIR=str(product / "absent"), GIT_INDEX_FILE=str(product / "missing"))
            for command in ("pin", "prepare", "prepare", "check"):
                result = cli(command, *args, env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertNotIn(str(base), result.stdout)
                if command == "pin":
                    self.assertFalse((project.parent / GUIDE).exists())
                    original = lock.read_bytes()
            self.assertEqual(original, lock.read_bytes())
            names = self.assert_lock(original, base, checkout, rev)
            self.assert_links(names, project.parent, checkout)
            self.assertEqual(local.read_text(), "---\nname: local-guide\ndescription: Keep local policy.\n---\n")
            self.assertEqual(index.read_text(), "Local instructions\n")
            self.assertEqual(delivery.git_output(checkout, "status", "--porcelain", "--ignored"), "")


class Failures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = Path(tmp.name).resolve() / "checkout"
        cls.rev = delivery.git_output(ROOT, "rev-parse", "HEAD").strip()
        dist.checkout(ROOT, cls.root, cls.rev)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.product = Path(tmp.name).resolve()
        self.lock = self.product / ".agents/skills.lock"
        self.folder = self.product / check_skills.GUIDES

    def action(self, action, *skills):
        return dist.run(action, self.root, self.product, self.rev, skills)

    def test_subset_check_does_not_install_or_change_selection(self):
        self.action("pin", GUIDE)
        self.assertRaises(ValueError, self.action, "check")
        self.assertFalse(self.folder.exists())
        self.action("prepare")
        self.assertEqual(list(self.action("check")), [GUIDE])
        self.assertEqual([p.name for p in self.folder.iterdir()], [GUIDE])
        before = self.lock.read_bytes()
        self.assertRaises(ValueError, self.action, "pin", SECOND)
        self.assertEqual(before, self.lock.read_bytes())
        # The selected guide links to a sibling which is not installed.
        source = (self.folder / GUIDE / "SKILL.md").resolve()
        sibling = source.parent / "../embedded-peripheral-drivers/SKILL.md"
        self.assertTrue(sibling.is_file())
        self.assertFalse((self.folder / "embedded-peripheral-drivers").exists())

    def test_revision_and_selection_are_explicit(self):
        for rev in ("HEAD", self.rev[:12], "0"*40):
            with self.subTest(rev=rev):
                self.assertRaises(ValueError, dist.run, "pin", self.root, self.product, rev)
        for skills in ((GUIDE, GUIDE), ("../invalid",), ("embedded-unknown",)):
            self.assertRaises(ValueError, self.action, "pin", *skills)
        self.assertRaises(ValueError, dist.run, "pin", self.root, self.root, self.rev)
        self.assertRaises(ValueError, dist.checkout, ROOT, self.root, self.rev)
        self.assertFalse(self.lock.exists())

    def test_forged_lock_fails_before_install(self):
        self.action("pin", GUIDE)
        expected = json.loads(self.lock.read_bytes())
        for key, value in (("version", True), ("revision", "0"*40), ("repository", "other"),
                           ("lock_sha256", "0"*64), ("skills", {GUIDE: "0"*64}),
                           ("skills", {}), ("extra", "invalid")):
            with self.subTest(key=key):
                self.lock.write_text(json.dumps(dict(expected, **{key: value})))
                self.assertRaises(ValueError, self.action, "prepare")
        self.lock.write_text('{"version":1,' + json.dumps(expected)[1:])
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertFalse(self.folder.exists())

    def test_local_conflict_checked_before_first_write(self):
        self.action("pin", GUIDE, SECOND)
        conflict = self.folder / SECOND
        conflict.mkdir(parents=True)
        marker = conflict / "SKILL.md"
        marker.write_text("Keep me")
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertFalse((self.folder / GUIDE).is_symlink())
        self.assertEqual(marker.read_text(), "Keep me")

    def test_wrong_entry_and_redirected_lock(self):
        self.action("pin", GUIDE)
        self.action("prepare")
        link = self.folder / GUIDE
        link.unlink()
        link.symlink_to(self.root / check_skills.GUIDES / SECOND)
        for action in ("prepare", "check"):
            self.assertRaises(ValueError, self.action, action)
        link.unlink()
        old = self.lock.rename(self.product / "other")
        self.lock.symlink_to(old)
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertFalse(link.is_symlink())

    def test_product_parent_symlinks(self):
        outside = self.product / "unmanaged"
        outside.mkdir()
        self.lock.parent.symlink_to(outside)
        self.assertRaises(ValueError, self.action, "pin", GUIDE)
        self.lock.parent.unlink()
        self.action("pin", GUIDE)
        self.folder.symlink_to(outside)
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertEqual(list(outside.iterdir()), [])

    def test_no_stale_discovery_entries_after_selection_change(self):
        self.action("pin", GUIDE, SECOND)
        self.action("prepare")
        record = json.loads(self.lock.read_bytes())
        del record["skills"][SECOND]
        self.lock.write_text(json.dumps(record))
        self.assertRaises(ValueError, self.action, "check")
        self.assertTrue((self.folder / SECOND).is_symlink())

    def test_duplicate_skill_under_different_folder(self):
        self.action("pin", GUIDE)
        alias = self.folder / "local-alias"
        alias.mkdir(parents=True)
        (alias / "SKILL.md").write_text(f'---\nname: "{GUIDE}"\ndescription: Local skill.\n---\n')
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertFalse((self.folder / GUIDE).is_symlink())

    def test_renamed_framework_alias_cannot_escape_selection(self):
        self.action("pin", GUIDE)
        self.action("prepare")
        # Keep an unrelated, locally managed skill link.
        own = self.product / "team"
        own.mkdir()
        (own / "SKILL.md").write_text("---\nname: local-blog\ndescription: Product only.\n---\n")
        (self.folder / "owner").symlink_to(own)
        self.action("check")
        alias = self.folder / "legacy"
        for name in (GUIDE, SECOND):
            with self.subTest(name=name):
                alias.symlink_to(self.root / check_skills.GUIDES / name)
                try:
                    self.assertRaises(ValueError, self.action, "check")
                    self.assertTrue(alias.is_symlink())
                finally:
                    alias.unlink()
        alias.mkdir()
        (alias / "SKILL.md").symlink_to(self.root / check_skills.GUIDES / SECOND / "SKILL.md")
        self.assertRaises(ValueError, self.action, "prepare")
        self.assertEqual((self.folder / "owner").resolve(), own)

    def test_indirect_discovery_alias(self):
        self.action("pin", GUIDE)
        self.action("prepare")
        team = self.product / "team"
        team.mkdir()
        legacy = self.folder / "legacy"
        legacy.symlink_to(team)
        body = team / "SKILL.md"
        body.symlink_to(self.root / check_skills.GUIDES / SECOND / "SKILL.md")
        for action in ("check", "prepare"):
            self.assertRaises(ValueError, self.action, action)
        self.assertEqual(legacy.resolve(), team)
        self.assertTrue(body.is_symlink())

    def test_new_cache_sources_are_read_only(self):
        for entry in (self.root, self.root / check_skills.GUIDES, self.root / check_skills.LOCK,
                      self.root / check_skills.GUIDES / GUIDE / "SKILL.md"):
            self.assertEqual(entry.stat().st_mode & 0o222, 0)
        self.action("pin", GUIDE)
        self.action("prepare")
        self.action("check")

    def test_hidden_drift_of_cross_directory_reference(self):
        cache = self.product / "changed"
        dist.checkout(ROOT, cache, self.rev)
        consumer = self.product / "consumer"
        consumer.mkdir()
        dist.run("pin", cache, consumer, self.rev, (GUIDE,))
        dist.run("prepare", cache, consumer, self.rev)
        ref = "docs/architecture/hardware-support.md"
        delivery.git_output(cache, "update-index", "--assume-unchanged", ref)
        (cache / ref).chmod(0o644)
        (cache / ref).write_text("Drift")
        self.assertEqual(delivery.git_output(cache, "status", "--porcelain"), "")
        self.assertRaises(ValueError, dist.run, "check", cache, consumer, self.rev)

    def test_discovery_checks_real_paths_scope_and_uniqueness(self):
        selected = self.action("pin", GUIDE)
        target = self.root / check_skills.GUIDES / GUIDE / "SKILL.md"
        local = self.product / "local-demo/SKILL.md"
        row = dict(name=GUIDE, scope="repo", enabled=True, path=str(target))
        own = dict(row, name="local-demo", path=str(local))
        host.verify([row, own], self.root, selected, local)
        for rows in ([row], [own], [own, row, row], [own, dict(row, enabled=False)],
                     [own, dict(row, scope="user")], [own, dict(row, path=str(local))]):
            self.assertRaises(ValueError, host.verify, rows, self.root, selected, local)
