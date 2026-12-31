"""Offline transport of public guides to an unrelated product without Git or symlinks."""
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from scripts import check_skills as guides, delivery, skill_distribution as dist, skill_export, skill_package

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "scripts/skill_package.py"
GUIDE = "embedded-architecture"
SECOND = "embedded-verification"


def digest(body):
    return hashlib.sha256(body).hexdigest()


class Package(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.base = Path(tmp.name).resolve()
        cls.rev = delivery.git_output(ROOT, "rev-parse", "HEAD").strip()
        cls.source = cls.base / "source"
        dist.checkout(ROOT, cls.source, cls.rev)
        archive = cls.base / "subset.zip"
        lock = dist.record(cls.rev, dist.manifest(cls.source, cls.rev), [GUIDE, SECOND])
        skill_export.build(cls.source, lock, archive)
        cls.original = archive.read_bytes()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.room = Path(tmp.name).resolve()
        self.product = self.room / "product with space"
        self.product.mkdir()
        self.archive = self.room / "guides.zip"
        self.installer = self.room / TOOL.name
        self.archive.write_bytes(self.original)
        self.expected = digest(self.original)
        shutil.copyfile(TOOL, self.installer)

    def pack(self, *names):
        command = [sys.executable, "-B", str(ROOT / "scripts/skill_distribution.py"), "pack",
                   "--checkout", self.source, "--rev", self.rev, "--package", self.archive]
        for name in names:
            command.extend(("--skill", name))
        result = subprocess.run(command, cwd=self.room, text=True, capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.expected = digest(self.archive.read_bytes())
        self.assertIn(self.expected, result.stdout)
        shutil.copyfile(TOOL, self.installer)

    def standalone(self, action, *, ok=True):
        # Neither the framework nor git/cargo may be on the receiver's import/search path.
        result = subprocess.run([sys.executable, "-I", "-B", self.installer, action, "--package", self.archive,
                                 "--sha256", self.expected, "--rev", self.rev, "--product", self.product],
                                cwd=self.room, env=dict(os.environ, PATH=""), text=True,
                                capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0 if ok else 1, result.stderr)
        self.assertNotIn(str(self.room), result.stderr + result.stdout)

    def test_independent_product(self):
        self.standalone("install")
        self.product = self.product.rename(self.room / "moved")
        self.standalone("check")
        agents = self.product / ".agents"
        self.assertEqual({p.name for p in (agents / "skills").iterdir()}, {GUIDE, SECOND})
        self.assertFalse(any(p.is_symlink() for p in agents.rglob("*")))
        self.assertEqual(len(list(agents.rglob("SKILL.md"))), 2)
        for name in (GUIDE, SECOND):
            doc = agents / "skills" / name / "SKILL.md"
            guides.check_links(self.product, doc, doc.read_text(encoding="utf-8"))

    def test_public_sources_and_reproducible_selection(self):
        # An independent CLI export in reverse order must match the first byte for byte.
        self.archive = self.room / "second.zip"
        self.pack(SECOND, GUIDE)
        self.assertEqual(self.archive.read_bytes(), self.original)
        self.standalone("install")
        agents = self.product / ".agents"
        data = agents / "moteframe"
        manifest = json.loads((data / "manifest.json").read_bytes())
        self.assertEqual(manifest["revision"], self.rev)
        self.assertEqual(manifest["repository"], dist.REPOSITORY)
        self.assertEqual(manifest["upstream"], guides.REFERENCE)
        self.assertEqual(manifest["license"], "Apache-2.0")
        for path in ("LICENSE", "NOTICE", "NOTICE.md", guides.LOCK):
            self.assertEqual((data / path).read_bytes(), (self.source / path).read_bytes())
        for origin, sha in manifest["sources"].items():
            self.assertEqual(sha, digest((self.source / origin).read_bytes()))
        self.assertIn("skills/embedded-architecture/SKILL.md", manifest["modified"])
        self.assertIn("moteframe/crates/moteframe-storage/storage-config-snapshot.md", manifest["modified"])
        self.assertTrue((data / "guides/embedded-peripheral-drivers/guide.md").is_file())
        self.assertTrue((data / "framework-rules.md").is_file())
        self.assertFalse(list(agents.rglob("AGENTS.md")))
        self.assertFalse(list(agents.rglob("*.pdf")))
        for name, sha in manifest["files"].items():
            path = agents / name
            self.assertEqual(sha, digest(path.read_bytes()))
            if path.suffix == ".md":
                guides.check_links(self.product, path, path.read_text(encoding="utf-8"))

    def test_full_selection_and_preserved_local_skill(self):
        self.archive = self.room / "all.zip"
        self.pack()
        local = self.product / ".agents/skills/private-demo/SKILL.md"
        local.parent.mkdir(parents=True)
        local.write_bytes(b"---\nname: private-demo\n---\n")
        rules = self.product / "AGENTS.md"
        rules.write_bytes(b"local rules\n")
        self.standalone("install")
        self.standalone("install")
        self.standalone("check")
        self.assertEqual(rules.read_bytes(), b"local rules\n")
        self.assertEqual(local.read_bytes(), b"---\nname: private-demo\n---\n")
        self.assertEqual({p.parent.name for p in self.product.rglob("SKILL.md")}, dist.NAMES | {"private-demo"})

    def test_pin_and_digest_required_before_writing(self):
        self.expected = "0" * 64
        self.standalone("install", ok=False)
        self.expected = digest(self.original)
        self.rev = "0" * 40
        self.standalone("install", ok=False)
        self.assertFalse(list(self.product.iterdir()))

    def corrupt(self, path, replace, *, link=False):
        # Compute a fresh transport digest to exercise the inner checks too.
        with zipfile.ZipFile(io.BytesIO(self.original)) as src, zipfile.ZipFile(self.archive, "w") as dest:
            for item in src.infolist():
                data = src.read(item)
                if item.filename == path:
                    if replace is None:
                        continue
                    data = replace
                    if link:
                        item.external_attr = 0o120777 << 16
                dest.writestr(item, data)
            if path not in src.namelist():
                extra = zipfile.ZipInfo(path)
                extra.create_system = 3
                extra.external_attr = 0o100644 << 16
                dest.writestr(extra, b"extra")
        self.expected = digest(self.archive.read_bytes())
        self.standalone("install", ok=False)
        self.assertFalse(list(self.product.iterdir()))

    def test_missing_changed_or_unattributed_payload(self):
        for path in ("moteframe/LICENSE", "moteframe/NOTICE", "moteframe/NOTICE.md",
                     "moteframe/embedded-skills.lock.json", "moteframe/framework-rules.md"):
            with self.subTest(path=path):
                self.corrupt(path, None)
        self.corrupt("moteframe/manifest.json", b'{"version":1,"version":2}')
        self.corrupt("skills.lock", b"{}")
        self.corrupt("skills/embedded-architecture/SKILL.md", b"# Changed\n")
        self.corrupt("moteframe/extra.md", b"extra")

    def test_only_regular_portable_members(self):
        self.corrupt("moteframe/NOTICE", b"../skills.lock", link=True)
        for name in ("../escape", "C:/x", "moteframe\\other", "moteframe/CON.txt", "MOTEFRAME/NOTICE"):
            with self.subTest(name=name):
                self.corrupt(name, b"bad")
        self.assertFalse((self.room / "escape").exists())

    def test_existing_product_is_never_replaced(self):
        for index, name in enumerate(("skills.lock", "skills/embedded-verification/SKILL.md",
                                      "skills/alias/SKILL.md", "moteframe/private")):
            self.product = self.room / f"existing-{index}"
            path = self.product / ".agents" / name
            path.parent.mkdir(parents=True)
            data = b'---\nname: "embedded-verification"\n---\n'
            path.write_bytes(data)
            self.standalone("install", ok=False)
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual([p for p in self.product.rglob("*") if p.is_file()], [path])

    def test_redirected_install_and_modified_content(self):
        outside = self.room / "outside"
        outside.mkdir()
        (self.product / ".agents").symlink_to(outside, target_is_directory=True)
        self.standalone("install", ok=False)
        self.assertFalse(list(outside.iterdir()))
        self.product = self.room / "real"
        self.product.mkdir()
        self.standalone("install")
        data = self.product / ".agents/moteframe"
        extra = data / "stale"
        extra.write_bytes(b"x")
        self.standalone("check", ok=False)
        extra.unlink()
        notice = data / "NOTICE"
        copy = outside / "NOTICE"
        notice.rename(copy)
        notice.symlink_to(copy)
        self.standalone("check", ok=False)
        notice.unlink()
        copy.rename(notice)
        reference = data / "guides/embedded-peripheral-drivers/guide.md"
        reference.write_bytes(b"edited")
        for action in ("check", "install"):
            self.standalone(action, ok=False)
        self.assertEqual(reference.read_bytes(), b"edited")

    def test_a_and_b_keep_independent_unselected_product_entry(self):
        local = self.product / ".agents/skills/embedded-ota-recovery/SKILL.md"
        local.parent.mkdir(parents=True)
        original = b"---\nname: product-recovery\ndescription: Product recovery.\n---\n"
        local.write_bytes(original)
        dist.run("pin", self.source, self.product, self.rev, (GUIDE, SECOND))
        self.standalone("install")
        self.standalone("check")
        self.assertEqual(local.read_bytes(), original)

    def test_a_and_b_reject_alternate_frontmatter_and_nested_duplicates(self):
        for index, (folder, header) in enumerate((
                ("group/alias", "name: embedded-architecture"),
                ("alias", '"name": embedded-architecture'),
                ("alias", "name: >-\n  embedded-verification"),
                ("alias", "'name': 'embedded-architecture' # local"),
                ("alias", 'name: "embedded-\\u0061rchitecture"'))):
            with self.subTest(header=header):
                self.product = self.room / f"duplicate-{index}"
                alias = self.product / ".agents/skills" / folder / "SKILL.md"
                alias.parent.mkdir(parents=True)
                alias.write_text(f"---\n{header}\ndescription: Local.\n---\n")
                with self.assertRaises(ValueError):
                    dist.run("pin", self.source, self.product, self.rev, (GUIDE, SECOND))
                self.standalone("install", ok=False)
                self.assertEqual([p for p in self.product.rglob("*") if p.is_file()], [alias])

    def test_failed_write_leaves_existing_pin_and_can_retry(self):
        dist.run("pin", self.source, self.product, self.rev, (GUIDE, SECOND))
        agents = self.product / ".agents"
        pin = agents / "skills.lock"
        original = pin.read_bytes()
        rules = self.product / "AGENTS.md"
        rules.write_bytes(b"product")
        files, names = skill_package.validate(self.original, self.expected, self.rev)
        open_file = Path.open

        def interrupt(path, mode="r", *args, **kwargs):
            if mode == "xb" and path == agents / "skills" / SECOND / "SKILL.md":
                raise OSError("simulated unavailable storage")
            return open_file(path, mode, *args, **kwargs)

        with patch.object(Path, "open", interrupt), self.assertRaises(OSError):
            skill_package.apply(self.product, files, names, install=True)
        self.assertEqual(list(agents.iterdir()), [pin])
        self.assertEqual(pin.read_bytes(), original)
        self.assertEqual(rules.read_bytes(), b"product")
        self.standalone("install")
        self.standalone("check")

    def test_visible_html_anchor_only(self):
        doc = self.product / "demo.md"
        for text, valid in (('<a id="demo-1"></a>', True), ('<!-- <a id="demo-1"></a> -->', False),
                            ('~~~\n<a id="demo-1"></a>\n~~~', False)):
            doc.write_text(text + "\n[anchor](#demo-1)\n")
            if valid:
                guides.check_links(self.product, doc, doc.read_text())
            else:
                with self.assertRaises(ValueError):
                    guides.check_links(self.product, doc, doc.read_text())
