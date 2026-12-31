"""Install or verify a pinned MoteFrame skill archive. Standalone, stdlib only."""
import argparse
from contextlib import ExitStack
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import re
import stat
import zipfile

REPOSITORY = "https://github.com/byx-darwin/moteframe"
MANIFEST = "moteframe/manifest.json"
UPSTREAM = "embedded-skills.lock.json"
REQUIRED = {"LICENSE", "NOTICE", "NOTICE.md", UPSTREAM}
LIMIT = 16 * 1024 * 1024


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(record):
    return (json.dumps(record, indent=2, sort_keys=True) + "\n").encode()


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate field")
    return result


def selection(rev, lock_digest, hashes, names):
    return {"version": 1, "repository": REPOSITORY, "revision": rev, "lock_sha256": lock_digest,
            "skills": {name: hashes[name] for name in sorted(names)}}


def reference(origin):
    """Keep secondary guides and rules out of all instruction discovery paths."""
    if origin == "AGENTS.md":
        return "moteframe/framework-rules.md"
    if origin.startswith(".agents/skills/"):
        return "moteframe/guides/" + origin.split("/")[2] + "/guide.md"
    return "moteframe/" + origin


def metadata(lock, sources, payload, upstream):
    originals = {reference(path): sha for path, sha in sources.items()}
    if len(originals) != len(sources):
        raise ValueError("source name collision")
    for name in lock["skills"]:
        originals[f"skills/{name}/SKILL.md"] = sources[f".agents/skills/{name}/SKILL.md"]
    if set(payload) != set(originals) | {"skills.lock"}:
        raise ValueError("unattributed or missing resource")
    files = {name: digest(body) for name, body in payload.items()}
    changed = sorted(path for path, sha in originals.items() if files[path] != sha)
    if any(not path.endswith(".md") or path == "moteframe/NOTICE.md" for path in changed):
        raise ValueError("unexpected modification")
    return {"version": 1, "repository": REPOSITORY, "revision": lock["revision"],
            "license": "Apache-2.0", "upstream": upstream, "sources": sources,
            "modified": changed, "files": files}


def check_name(name):
    for part in name.split("/"):
        if (not re.fullmatch(r"[\w.+-]+", part, re.ASCII) or part.endswith(".")
                or PureWindowsPath(part).is_reserved() or part.casefold() in (".git", ".agents", ".codex")):
            raise ValueError("invalid package path")


def unpack(raw):
    files = {}
    spelling = {}
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        remaining = LIMIT
        for entry in archive.infolist():
            name = entry.orig_filename
            check_name(name)
            if (entry.filename != name or name in files or entry.compress_type != zipfile.ZIP_STORED
                    or entry.compress_size != entry.file_size or entry.file_size > remaining
                    or entry.create_system != 3 or entry.external_attr != (stat.S_IFREG | 0o644) << 16):
                raise ValueError("expected distinct regular files")
            remaining -= entry.file_size
            path = PurePosixPath(name)
            for part in (path, *path.parents):
                if spelling.setdefault(str(part).casefold(), part) != part:
                    raise ValueError("conflicting package paths")
            files[name] = archive.read(entry)
    if files.keys() & parents(files):
        raise ValueError("file shadows a directory")
    return files


def validate(raw, sha256, rev):
    if len(raw) > LIMIT or digest(raw) != sha256 or not re.fullmatch("[0-9a-f]{40}", rev):
        raise ValueError("invalid archive or pin")
    files = unpack(raw)
    manifest = files.pop(MANIFEST)
    sources = json.loads(manifest, object_pairs_hook=unique)["sources"]
    lock = json.loads(files["skills.lock"], object_pairs_hook=unique)
    pinned = files[reference(UPSTREAM)]
    v5 = json.loads(pinned, object_pairs_hook=unique)
    names = set(lock["skills"])
    known = v5["sha256"]
    if (not names or v5["version"] != 5 or not names <= known.keys()
            or any(not re.fullmatch("embedded-[a-z0-9-]+", n) for n in known)
            or v5["upstream"]["license"] != "Apache-2.0" or not REQUIRED <= sources.keys()):
        raise ValueError("invalid guide selection or attribution")
    expected = selection(rev, digest(pinned), known, names)
    guide_paths = {f".agents/skills/{n}/SKILL.md": sha for n, sha in known.items()}
    for origin, sha in sources.items():
        if origin.startswith(".agents/skills/"):
            if guide_paths.get(origin) != sha:
                raise ValueError("invalid guide provenance")
        else:
            check_name(origin)
            if origin != "AGENTS.md" and PurePosixPath(origin).name.casefold() in {"agents.md", "skill.md"}:
                raise ValueError("unexpected instruction entry")
        if not re.fullmatch("[a-f0-9]{64}", sha) or v5["resources"].get(origin, sha) != sha:
            raise ValueError("invalid source digest")
    for path in REQUIRED:
        if not files[reference(path)] or digest(files[reference(path)]) != sources[path]:
            raise ValueError("missing or modified notice or lock")
    if (files["skills.lock"] != encode(expected)
            or manifest != encode(metadata(expected, sources, files, v5["upstream"]))):
        raise ValueError("inconsistent manifest")
    files[MANIFEST] = manifest
    return files, names


def framework_alias(link, root, known):
    """Recognize a renamed guide directory or SKILL.md from this or an older cache."""
    target = link.resolve()
    if target.is_relative_to(root):
        return True
    if target.name == "SKILL.md":
        target = target.parent
    return target.name in known and target.parent.parts[-2:] == (".agents", "skills")


def check_local_name(skill, selected):
    """Read the supported scalar forms without evaluating YAML tags or aliases."""
    with skill.open("rb") as stream:
        lines = stream.read(65536).decode("utf-8-sig", errors="replace").splitlines()
    if lines[:1] != ["---"]:
        return
    for i, line in enumerate(lines[1:], 1):
        if line.strip() == "---":
            return
        field = re.fullmatch(r"""(?:name|'name'|"name")\s*:\s*(.*)""", line)
        if not field:
            continue
        value = re.sub(r"\s+#.*$", "", field[1]).strip()
        if not value or re.fullmatch(r"[>|][+-]?[1-9]?", value):
            value = next((s.strip() for s in lines[i+1:] if s.strip()), "")
        if value.startswith('"'):
            value = json.loads(value)
        elif value.startswith("'") and value.endswith("'"):
            value = value[1:-1].replace("''", "'")
        elif not re.fullmatch(r"[\w.-]+", value):
            raise ValueError("ambiguous product skill name")
        if value.casefold() in selected:
            raise ValueError("product skill declares a selected name")
    raise ValueError("incomplete product skill header")


def local_conflicts(folder, root, names, known):
    """Host discovery also includes nested groups. Never recurse through links."""
    if not folder.exists():
        return
    selected = set(names)
    pending = [folder]
    while pending:
        parent = pending.pop()
        for entry in parent.iterdir():
            if parent == folder:
                if entry.name in selected:
                    continue
                if entry.name.casefold() in selected:
                    raise ValueError("case collision with a selected guide")
            if redirected(entry.lstat()):
                if (entry.name in known or framework_alias(entry, root, known)
                        or framework_alias(entry / "SKILL.md", root, known)):
                    raise ValueError("linked framework guide outside the selection")
            elif entry.is_dir():
                pending.append(entry)
            elif entry.name == "SKILL.md" and entry.is_file():
                check_local_name(entry, selected)


def redirected(info):
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)


def regular(path, directory=False):
    """Reject redirected parents, including Windows junctions."""
    if not os.path.lexists(path):
        return False
    info = path.lstat()
    expected = stat.S_ISDIR if directory else stat.S_ISREG
    if not expected(info.st_mode) or redirected(info):
        raise ValueError("unexpected file type")
    return True


def verify(agents, files, roots):
    """The selection and its resource directory are exclusively managed."""
    directories = parents(files)
    pending = list(roots)
    found = {"skills.lock"}
    while pending:
        folder = pending.pop()
        if not regular(folder, directory=True):
            raise ValueError("missing installed directory")
        for child in folder.iterdir():
            name = child.relative_to(agents).as_posix()
            if name in files:
                found.add(name)
            elif name in directories:
                pending.append(child)
            else:
                raise ValueError("extra product file")
    if found != files.keys():
        raise ValueError("incomplete package")
    for name, body in files.items():
        path = agents / name
        if not regular(path) or path.stat().st_size != len(body) or path.read_bytes() != body:
            raise ValueError("installed bytes changed")


def parents(files):
    return {p.as_posix() for name in files for p in Path(name).parents}


def apply(product, files, names, *, install):
    agents = product / ".agents"
    folder = agents / "skills"
    lock = agents / "skills.lock"
    data = agents / "moteframe"
    if not regular(product, directory=True):
        raise ValueError("expected existing product")
    regular(agents, directory=True)
    regular(folder, directory=True)
    known = json.loads(files[reference(UPSTREAM)])["sha256"]
    local_conflicts(folder, data, names, known)
    roots = [data, *(folder / name for name in sorted(names))]
    pinned = regular(lock)
    if not install or any(os.path.lexists(path) for path in roots):
        verify(agents, files, roots)
        return
    if pinned and (lock.stat().st_size != len(files["skills.lock"]) or lock.read_bytes() != files["skills.lock"]):
        raise ValueError("existing lock differs")
    # Register only paths this invocation created exclusively. Existing product
    # directories and a matching pre-pinned lock never enter the undo list.
    with ExitStack() as undo:
        for name in sorted(parents(files)):
            path = agents / name
            if path in (agents, folder) and regular(path, directory=True):
                continue
            path.mkdir()
            undo.callback(path.rmdir)
        for name, body in sorted(files.items()):
            if name == "skills.lock" and pinned:
                continue
            path = agents / name
            with path.open("xb") as out:
                undo.callback(path.unlink)
                out.write(body)
        verify(agents, files, roots)
        undo.pop_all()


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("action", choices=("install", "check"))
    parser.add_argument("--product", type=Path, required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--rev", required=True)
    args = parser.parse_args()
    try:
        with args.package.open("rb") as stream:
            files, names = validate(stream.read(LIMIT + 1), args.sha256, args.rev)
        apply(args.product, files, names, install=args.action == "install")
    except (ValueError, KeyError, IndexError, AttributeError, TypeError, OSError, RuntimeError, zipfile.BadZipFile):
        parser.exit(1, "Package failed. Check pin, integrity, local paths and product conflicts.\n")
    print(args.action, len(names), "embedded guides at", args.rev)


if __name__ == "__main__":
    main()
