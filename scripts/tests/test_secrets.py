"""Exercise the repository's secret scan from a parent checkout with a linked tree."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[2]


@unittest.skipUnless(shutil.which("gitleaks"), "requires the repository's gitleaks hook tool")
class WorktreeScanTests(unittest.TestCase):
    def test_only_public_metadata_in_real_checkouts_is_exempt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}

            def git(*args):
                subprocess.run(["git", "-c", "core.hooksPath=/dev/null", "-c", "user.name=Test",
                                "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false",
                                *args], cwd=root, env=env, check=True, capture_output=True)

            def scan(expected):
                result = subprocess.run(["make", "secrets"], cwd=root, env=env, capture_output=True)
                self.assertEqual(result.returncode == 0, expected, result.stderr.decode())
                if not expected:
                    self.assertRegex(result.stderr.decode(), r"leaks found: [1-9]\d*")

            git("init", "--quiet")
            git("commit", "--allow-empty", "-qm", "fixture")
            child = root / ".worktree" / "board [a]+"
            git("worktree", "add", "--detach", str(child), "HEAD")
            for path in ("Makefile", ".gitleaks.toml"):
                shutil.copy(REPO / path, root / path)
            (root / "scripts").mkdir()
            for name in ("check_secrets.py", "check_boundary.py"):
                shutil.copy(REPO / "scripts" / name, root / "scripts")

            heading = "-----BEGIN " + "PRIVATE KEY-----\n"
            footer = "\n-----END " + "PRIVATE KEY-----\n"
            example = heading + "```\n\nPKCS#8 support is gated under the `pkcs8` feature." + footer
            metadata = Path("devices/target/debug/deps/libp256-ab12.rmeta")
            for directory in (root, child):
                dst = directory / metadata
                dst.parent.mkdir(parents=True)
                dst.write_text(example)
            scan(True)

            # Only the generated checksum field is allowed. The guide lock separately
            # recomputes the checksum from the exact file bytes.
            digest = hashlib.sha256(b"public fixture").hexdigest()
            line = f'    "scripts/tests/test_secrets.py": "{digest}",\n'
            lock = root / "embedded-skills.lock.json"
            lock.write_text('{\n  "resources": {\n' + line + '    "next": "ok"\n  }\n}\n')
            scan(True)
            for path, text in ((child / "copy.json", line),
                               (lock, line + line.replace("test_secrets", "more_secrets")),
                               (lock, line.replace(digest, digest[:48]))):
                path.write_text(text)
                scan(False)
                path.unlink()
            lock.write_text(line)
            scan(True)

            # A similarly named but unregistered checkout still gets the parent policy.
            stray = root / ".worktree" / "board a" / metadata
            stray.parent.mkdir(parents=True)
            stray.write_text(example)
            scan(False)
            stray.unlink()

            # An unrelated PEM-shaped fixture is detected in the very same metadata path.
            (child / metadata).write_text(heading + "A" * 80 + footer)
            scan(False)
            (child / metadata).unlink()
            for path in (child / "devices" / "example.rs", child / "tools" / "target" / "example.txt"):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(example)
                scan(False)
                path.unlink()

            # The policy already excludes the root build cache of each checkout.
            (child / "target").mkdir()
            (child / "target" / "cached-example.txt").write_text(example)
            scan(True)
