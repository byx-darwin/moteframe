"""Pin MoteFrame guides in a separate product. No remote fetch or Cargo invocation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

if __package__:
    from . import check_skills as guides
    from .skill_package import REPOSITORY, local_conflicts, selection
    from .contract_review import unique
    from .delivery import git_env, git_output
else:
    import check_skills as guides
    from skill_package import REPOSITORY, local_conflicts, selection
    from contract_review import unique
    from delivery import git_env, git_output

NAMES = {Path(p).parent.name for p in guides.ROOT_FILES if p.startswith(guides.GUIDES + "/")}


def revision(rev):
    if not re.fullmatch("[0-9a-f]{40}", rev):
        raise ValueError("expected the full lowercase MoteFrame commit")


def disjoint(first, second):
    if first == second or first in second.parents or second in first.parents:
        raise ValueError("use separate directories")


def protect_sources(root):
    """Remove write bits only on newly materialized sources. Leave Git metadata alone."""
    for folder, directories, files in os.walk(root):
        if folder == str(root):
            directories.remove(".git")
        for name in directories + files:
            path = Path(folder) / name
            path.chmod(path.stat().st_mode & ~0o222)


def checkout(source, destination, rev):
    """Materialize only the named commit from a trusted local repository."""
    revision(rev)
    source = source.resolve(strict=True)
    if not source.is_dir() or git_output(source, "rev-parse", "--show-toplevel").rstrip("\n") != str(source):
        raise ValueError("expected a local source checkout")
    if git_output(source, "cat-file", "-t", rev) != "commit\n":
        raise ValueError("expected a commit object")
    if os.path.lexists(destination):
        raise ValueError("checkout destination already exists")
    destination = destination.resolve()
    disjoint(source, destination)
    with tempfile.TemporaryDirectory(dir=destination.parent, prefix="mf-guides-") as tmp:
        root = Path(tmp) / "checkout"
        git_output(tmp, "init", "--quiet", "--template=", str(root))
        # Only a literal local path may supply objects. No remote, submodule,
        # alternate object store or checkout of the source's current branch.
        subprocess.run(["git", "--no-replace-objects", "fetch", "--depth=1", "--no-tags",
                        "--no-recurse-submodules", "--no-write-fetch-head", "--", str(source), rev],
                       cwd=root, env=dict(git_env(), GIT_ALLOW_PROTOCOL="file"),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=90)
        git_output(root, "checkout", "--detach", "--quiet", rev)
        manifest(root, rev)
        protect_sources(root)
        if os.path.lexists(destination):
            raise ValueError("checkout destination already exists")
        root.rename(destination)
        destination.chmod(destination.stat().st_mode & ~0o222)


def verify_tree(root, rev):
    """Git status alone can miss edited files marked assume-unchanged."""
    if (not (root / ".git").is_dir() or (root / ".git").is_symlink()
            or git_output(root, "rev-parse", "--show-toplevel").rstrip("\n") != str(root)
            or git_output(root, "rev-parse", "HEAD").strip() != rev
            or git_output(root, "rev-parse", "--abbrev-ref", "HEAD") != "HEAD\n"):
        raise ValueError("expected an independent detached checkout at the pinned revision")
    if (git_output(root, "diff-index", "--cached", "--name-only", rev, "--")
            or git_output(root, "ls-files", "--others", "-z", text=False)):
        raise ValueError("unexpected checkout inputs")
    entries = git_output(root, "ls-tree", "-rz", rev, text=False)
    for entry in entries.rstrip(b"\0").split(b"\0"):
        metadata, name = entry.split(b"\t", 1)
        mode, kind, oid = metadata.split()
        path = root / os.fsdecode(name)
        if (kind != b"blob" or mode not in (b"100644", b"100755") or not path.is_file()
                or path.resolve() != path or bool(path.stat().st_mode & 0o111) != (mode == b"100755")):
            raise ValueError("expected regular files matching the pinned tree")
        data = path.read_bytes()
        blob = b"blob %d\0" % len(data) + data
        if hashlib.sha1(blob, usedforsecurity=False).hexdigest().encode() != oid:
            raise ValueError("checkout bytes differ from the pinned tree")


def manifest(root, rev):
    verify_tree(root, rev)
    raw = (root / guides.LOCK).read_bytes()
    upstream = json.loads(raw, object_pairs_hook=unique)
    hashes, _ = guides.inventory(root, NAMES)
    if (upstream["version"] != 5 or upstream["sha256"] != hashes
            or set(upstream["routes"]) != NAMES or upstream["upstream"] != guides.REFERENCE):
        raise ValueError("inconsistent embedded guide lock")
    for ref, digest in upstream["resources"].items():
        resource = guides.local(root, root, ref)
        if hashlib.sha256(resource.read_bytes()).hexdigest() != digest:
            raise ValueError("inconsistent guide resource")
    return hashlib.sha256(raw).hexdigest(), hashes


def record(rev, upstream, names):
    digest, hashes = upstream
    if not names or len(names) != len(set(names)) or not set(names) <= NAMES:
        raise ValueError("expected a nonempty selection of distinct reviewed guides")
    return selection(rev, digest, hashes, names)


def read_lock(path, rev, upstream):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
        raise ValueError("expected a regular skills.lock")
    saved = json.loads(path.read_bytes(), object_pairs_hook=unique)
    if not isinstance(saved, dict) or not isinstance(saved.get("skills"), dict):
        raise ValueError("invalid skills.lock")
    expected = record(rev, upstream, saved["skills"])
    if type(saved.get("version")) is not int or saved != expected:
        raise ValueError("skills.lock differs from the pinned selection")
    return saved


def links(folder, root, names):
    """Preflight the entire selection before creating any discovery entry."""
    local_conflicts(folder, root, names, NAMES)
    missing = {}
    for name in names:
        target = root / guides.GUIDES / name
        link = folder / name
        relative = os.path.relpath(target, folder)
        if not os.path.lexists(link):
            missing[link] = relative
        elif (not link.is_symlink() or os.readlink(link) != relative
              or (link / "SKILL.md").resolve(strict=True) != target / "SKILL.md"):
            raise ValueError("local skill conflict or incorrect discovery link")
    return missing


def run(action, checkout, product, rev, skills=()):
    """Pin once, prepare missing links, or check without any product writes."""
    revision(rev)
    root = checkout.resolve(strict=True)
    product = product.resolve(strict=True)
    disjoint(root, product)
    agents = product / ".agents"
    folder = agents / "skills"
    lock = agents / "skills.lock"
    if not product.is_dir() or any(p.is_symlink() or (p.exists() and not p.is_dir()) for p in (agents, folder)):
        raise ValueError("expected local product directories")
    upstream = manifest(root, rev)
    if action == "pin":
        expected = record(rev, upstream, skills or NAMES)
        links(folder, root, expected["skills"])
        if os.path.lexists(lock):
            if read_lock(lock, rev, upstream) != expected:
                raise ValueError("refusing to replace an existing selection")
        else:
            agents.mkdir(exist_ok=True)
            with lock.open("x", encoding="utf-8") as out:
                json.dump(expected, out, sort_keys=True, indent=2)
                out.write("\n")
        return expected["skills"]
    if action not in ("prepare", "check") or skills:
        raise ValueError("select skills only when pinning")
    selected = read_lock(lock, rev, upstream)["skills"]
    missing = links(folder, root, selected)
    if action == "prepare" and missing:
        folder.mkdir(exist_ok=True)
        for link, target in missing.items():
            link.symlink_to(target, target_is_directory=True)
        missing = links(folder, root, selected)
    if missing:
        raise ValueError("missing discovery links")
    return selected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ("checkout", "pin", "prepare", "check", "pack"):
        cmd = commands.add_parser(name, allow_abbrev=False)
        cmd.add_argument("--checkout", required=True, type=Path)
        cmd.add_argument("--rev", required=True)
        if name == "checkout":
            cmd.add_argument("--source", required=True, type=Path)
        elif name == "pack":
            cmd.add_argument("--package", required=True, type=Path)
        else:
            cmd.add_argument("--product", required=True, type=Path)
        if name in ("pin", "pack"):
            cmd.add_argument("--skill", action="append", default=[], help="repeat for a subset, default all")
    args = parser.parse_args()
    try:
        if args.action == "checkout":
            checkout(args.source, args.checkout, args.rev)
            print("Prepared independent checkout", args.rev)
        elif args.action == "pack":
            if __package__:
                from .skill_export import build
            else:
                from skill_export import build
            revision(args.rev)
            root = args.checkout.resolve(strict=True)
            disjoint(root, args.package.resolve())
            lock = record(args.rev, manifest(root, args.rev), args.skill or NAMES)
            print("SHA-256", build(root, lock, args.package))
        else:
            selected = run(args.action, args.checkout, args.product, args.rev, getattr(args, "skill", ()))
            print(args.action, len(selected), "embedded guides at", args.rev)
    except (ValueError, OSError, KeyError, TypeError, RecursionError, RuntimeError, subprocess.SubprocessError):
        parser.exit(1, f"{args.action} failed. Check local inputs, revision, guides and product conflicts.\n")


if __name__ == "__main__":
    main()
