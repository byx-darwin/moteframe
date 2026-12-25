"""Scan every registered checkout using the parent checkout's Gitleaks policy."""
import json
from pathlib import Path
import re
import subprocess
import tempfile

from check_boundary import registered_project_worktrees


def scan(directory, config, ignore_root):
    subprocess.run(["gitleaks", "dir", ".", "--config", str(config), "--gitleaks-ignore-path",
                    str(ignore_root), "--redact", "--no-banner", "--max-target-megabytes", "1",
                    "--timeout", "180"], cwd=directory, check=True)


def main():
    root = Path.cwd()
    policy = root / ".gitleaks.toml"
    children = sorted(registered_project_worktrees(root))
    if not children:
        scan(root, policy, root)
        return

    # The second pass scans these checkouts with their own relative paths.
    # Unregistered directories stay in the parent scan.
    paths = ["^" + re.escape(child.relative_to(root).as_posix()) + "(/|$)" for child in children]
    with tempfile.TemporaryDirectory() as tmp:
        parent_policy = Path(tmp) / "parent.toml"
        parent_policy.write_text(
            f"[extend]\npath = {json.dumps(str(policy), ensure_ascii=False)}\n"
            '[[allowlists]]\ndescription = "Scanned in their own checkout"\n'
            f"paths = {json.dumps(paths, ensure_ascii=False)}\n",
            encoding="utf-8",
        )
        scan(root, parent_policy, root)
    for child in children:
        scan(child, policy, root)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode)
