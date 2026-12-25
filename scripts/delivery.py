"""Offline dependency ordering, synthetic SDK switching and consumer policy checks."""
import argparse
from datetime import date
import graphlib
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

if __package__:
    from .contract_review import label, unique
else:
    from contract_review import label, unique

ROOT = Path(__file__).resolve().parents[1]


def startup(graph, selected):
    """Audit a resolved selection. Never add Cargo features or implicitly order them."""
    active = set(selected)
    if not active or len(active) != len(selected) or not active <= graph.keys():
        raise ValueError("invalid module selection")
    owners = {}
    edges = {}
    for name in sorted(active):
        spec = graph[name]
        for kind, values in spec.items():
            if (kind not in {"requires", "after", "needs", "provides", "excludes", "pins"}
                    or not isinstance(values, list) or len(set(values)) != len(values)):
                raise ValueError("invalid module field")
            for value in values:
                label(value)
            if kind in {"requires", "after", "excludes"} and not set(values) <= graph.keys():
                raise ValueError("unknown module")
        if set(spec.get("requires", [])) - active or active.intersection(spec.get("excludes", [])):
            raise ValueError(f"{name}: missing dependency or conflicting selection")
        for kind in ("provides", "pins"):
            for value in spec.get(kind, []):
                if (kind, value) in owners:
                    raise ValueError(f"{name}: duplicate owner of {value}")
                owners[kind, value] = name
        edges[name] = sorted(active.intersection(spec.get("after", [])))
    order = list(graphlib.TopologicalSorter(edges).static_order())
    ready = {}
    for name in order:
        ready[name] = set(edges[name])
        for dep in edges[name]:
            ready[name].update(ready[dep])
        for capability in graph[name].get("needs", []):
            if owners.get(("provides", capability)) not in ready[name]:
                raise ValueError(f"{name}: provider missing or not ordered before consumer")
    return order


def policies(revision="HEAD"):
    if revision != "HEAD" and not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("invalid framework revision")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True,
                                       stderr=subprocess.DEVNULL, timeout=30)

    return policy_map((Path(entry), git("show", revision + ":" + entry))
                      for entry in git("ls-tree", "-r", "--name-only", revision, "--", "docs/standards").splitlines()
                      if Path(entry).parent == Path("docs/standards") and entry.endswith(".md"))


def policy_map(documents):
    result = {}
    for path, text in documents:
        for key in re.findall(r"^(?:## |\| |(?:- )?\*\*)([A-Z]+-\d\d)\b", text, re.M):
            if key in result:
                raise ValueError("ambiguous policy")
            result[key] = path.name
    return result


def digest(data):
    return hashlib.sha256(data).hexdigest()


def check_index(record, revision, lock, binary, rules, today):
    validate_record(record, today, rules)
    if (record["revision"] != revision or record["lock_sha256"] != digest(lock)
            or record["bin"] != label(binary)):
        raise ValueError("review framework revision, product lock and bin")


def selection(profile):
    if (not isinstance(profile, dict) or set(profile) != {"target", "features", "framework"}
            or not isinstance(profile["framework"], dict) or not profile["framework"]):
        raise ValueError("missing release selection")
    label(profile["target"])
    for name in profile["framework"]:
        label(name)
    for flags in [profile["features"], *profile["framework"].values()]:
        if not isinstance(flags, list) or sorted(set(map(label, flags))) != flags:
            raise ValueError("expected sorted unique feature names")


def validate_record(record, today=None, rules=None):
    required = {"revision", "lock_sha256", "bin", "rules"}
    if isinstance(record, dict) and "profile" in record:
        selection(record["profile"])
        required.add("profile")
    if (not isinstance(record, dict) or set(record) != required
            or not re.fullmatch("[0-9a-f]{40}", label(record["revision"]))
            or not re.fullmatch("[0-9a-f]{64}", label(record["lock_sha256"]))
            or not isinstance(record["rules"], dict) or not {"DS-01", "DS-02"} <= record["rules"].keys()):
        raise ValueError("missing framework revision, product lock, bin or required clauses")
    label(record["bin"])
    for key, row in record["rules"].items():
        if (not re.fullmatch(r"[A-Z]+-\d\d", key) or not isinstance(row, dict)
                or not label(row.get("source")).endswith(".md")
                or (rules is not None and rules.get(key) != row["source"])):
            raise ValueError("unknown clause or wrong standards file")
        fields = {"source", "mode", "scope", "evidence"}
        if row.get("mode") == "exception":
            fields |= {"reason", "protection", "approval", "reviewed", "expires", "exit"}
            expires = date.fromisoformat(row.get("expires", ""))
            if (row.get("reviewed") != record["revision"] or expires.isoformat() != row["expires"]
                    or (today is not None and expires <= today)):
                raise ValueError("stale compatibility decision")
        elif row.get("mode") == "strengthen":
            fields.add("constraint")
        elif row.get("mode") != "inherit":
            raise ValueError("invalid inheritance mode")
        if set(row) != fields:
            raise ValueError("missing or unsupported policy fields")
        for value in row.values():
            label(value)


def upgrade(old, new):
    """Do not silently drop inherited coverage or carry decisions across a change."""
    validate_record(old)
    validate_record(new)
    if old["bin"] != new["bin"] or not old["rules"].keys() <= new["rules"].keys():
        raise ValueError("review missing product or policy coverage")
    if "profile" in old and "profile" not in new:
        raise ValueError("cannot remove release selection")
    changed = any(old.get(key) != new.get(key) for key in ("revision", "lock_sha256", "profile"))
    for key, rule in old["rules"].items():
        replacement = new["rules"][key]
        if (rule["mode"] == "exception" and replacement["mode"] != "exception"
                and rule["evidence"] == replacement["evidence"]):
            raise ValueError("exception closure requires new evidence")
        if replacement["mode"] == "exception":
            # Approval and evidence must both track a new or changed decision.
            fields = ("mode", "source", "scope", "expires", "reason", "protection", "exit")
            if changed or any(rule.get(field) != replacement[field] for field in fields):
                if (rule.get("approval") == replacement["approval"]
                        or rule["evidence"] == replacement["evidence"]):
                    raise ValueError("renew both approval and evidence for the exception")
        if changed and key == "DS-02":
            if rule["evidence"] == replacement["evidence"]:
                raise ValueError("refresh upgrade or compatibility evidence")
        if (rule["scope"] != replacement["scope"] or
                (rule["mode"] == "strengthen" and rule["constraint"] != replacement.get("constraint"))):
            if replacement["mode"] != "exception" or rule["evidence"] == replacement["evidence"]:
                raise ValueError("scope or constraint changes require a newly reviewed exception")


def check_rollback(original, current):
    validate_record(original)
    validate_record(current)
    if any(original[field] != current[field] for field in ("revision", "lock_sha256", "bin")):
        raise ValueError("rollback target differs")
    if "profile" in original and original["profile"] != current.get("profile"):
        raise ValueError("rollback profile differs")
    upgrade(original, current)
    if original["rules"]["DS-02"]["evidence"] == current["rules"]["DS-02"]["evidence"]:
        raise ValueError("rollback requires fresh verification")


def check_config(*directories):
    # Cargo discovers configuration from cwd, not from --manifest-path.
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    for directory in directories:
        for parent in (directory.resolve(), *directory.resolve().parents):
            for name in ("config", "config.toml"):
                path = parent / ".cargo" / name
                if path.parent.resolve() != home and (path.exists() or path.is_symlink()):
                    raise ValueError("unreviewed Cargo configuration")


def normal_dependencies(node, packages):
    for edge in node["deps"]:
        target = edge["pkg"]
        if (any(k["kind"] is None for k in edge["dep_kinds"])
                and not any("proc-macro" in t["kind"] for t in packages[target]["targets"])):
            yield target


def resolved(record, manifest, framework=ROOT):
    """Resolve one standalone product. Never execute a build script or product binary."""
    check_config(ROOT, framework, manifest.parent)
    profile = record["profile"]
    target = profile["target"]
    if target not in subprocess.check_output(["rustc", "--print", "target-list"], cwd=ROOT,
                                             text=True, timeout=30).splitlines():
        raise ValueError("unknown target")
    args = ["cargo", "metadata", "--format-version", "1", "--frozen", "--filter-platform", target,
            "--manifest-path", str(manifest.resolve()), "--no-default-features"]
    if profile["features"]:
        args += ["--features", ",".join(profile["features"])]
    meta = json.loads(subprocess.check_output(args, cwd=ROOT, stderr=subprocess.DEVNULL, timeout=90))
    root = meta["resolve"]["root"]
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    if (meta["workspace_members"] != [root] or Path(meta["workspace_root"]).resolve() != manifest.parent.resolve()
            or Path(packages[root]["manifest_path"]).resolve() != manifest.resolve()):
        raise ValueError("expected standalone product")
    binary, = [t for t in packages[root]["targets"] if t["name"] == record["bin"] and t["kind"] == ["bin"]]
    if (sorted(nodes[root]["features"]) != profile["features"]
            or not set(binary.get("required-features", [])) <= set(profile["features"])):
        raise ValueError("disabled release bin or different selection")
    providers = {}
    for base in (framework, framework / "devices"):
        raw = subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps", "--frozen",
                                       "--manifest-path", str(base / "Cargo.toml")], cwd=ROOT,
                                      stderr=subprocess.DEVNULL, timeout=30)
        providers.update({p["name"]: Path(p["manifest_path"]).resolve() for p in json.loads(raw)["packages"]})
    # Dev and build edges cannot count as linked product providers.
    seen, work, actual = set(), [root], {}
    while work:
        key = work.pop()
        if key in seen:
            continue
        seen.add(key)
        node, pkg = nodes[key], packages[key]
        work.extend(normal_dependencies(node, packages))
        name = pkg["name"]
        if key == root or name not in providers:
            continue
        rev = record["revision"]
        uri = "git+https://github.com/byx-darwin/moteframe"
        if pkg["source"] is None:
            if Path(pkg["manifest_path"]).resolve() != providers[name]:
                raise ValueError("unexpected local framework")
        elif pkg["source"] not in {uri + suffix + "?rev=" + rev + "#" + rev for suffix in ("", ".git")}:
            raise ValueError("wrong framework source or revision")
        if name in actual:
            raise ValueError("duplicate provider")
        actual[name] = sorted(node["features"])
    if actual != profile["framework"]:
        raise ValueError("unexpected release dependencies")
    # Metadata may unify development-only features. Check the normal target tree independently.
    tree = ["cargo", "tree", "--frozen", "--target", target, "--edges", "normal,no-proc-macro", "--prefix", "none",
            "--format", "{p}|{f}", *args[args.index("--manifest-path"):]]
    lines = subprocess.check_output(tree, cwd=ROOT, stderr=subprocess.DEVNULL, text=True, timeout=90)
    expected = {**actual, packages[root]["name"]: profile["features"]}
    confirmed = set()
    for line in lines.splitlines():
        package, _, flags = line.removesuffix(" (*)").rpartition("|")
        name = package.split(" ", 1)[0]
        if name in expected:
            if sorted(flags.split(",") if flags else []) != expected[name]:
                raise ValueError("normal features differ")
            confirmed.add(name)
    if confirmed != expected.keys():
        raise ValueError("missing normal dependency")


def downstream(path, binary, previous=None, strict=False, rollback=None, framework=ROOT):
    """Check declarations, optionally resolving the frozen product graph."""
    try:
        import tomllib
    except ImportError:
        raise ValueError("product checks require Python 3.11 or later") from None

    def read(p):
        if p.is_symlink() or not p.is_file() or p.stat().st_size > 1048576:
            raise ValueError("expected a bounded regular input")
        return p.read_bytes()

    manifest = tomllib.loads(read(path.with_name("Cargo.toml")).decode())
    if binary not in {item["name"] for item in manifest.get("bin", [])}:
        raise ValueError("expected an explicit product bin")
    lock = read(path.with_name("Cargo.lock"))
    if not tomllib.loads(lock.decode()).get("package"):
        raise ValueError("empty product lock")
    framework = framework.resolve()

    def head():
        return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=framework, text=True,
                                       stderr=subprocess.DEVNULL, timeout=30).strip()

    revision = head()
    record = json.loads(read(path), object_pairs_hook=unique)
    check_index(record, revision, lock, binary, policies(revision), date.today())
    if previous:
        old = json.loads(read(previous), object_pairs_hook=unique)
        validate_record(old, rules=policies(old["revision"]))
        upgrade(old, record)
        if old["revision"] != revision and not rollback:
            result = subprocess.run(["git", "merge-base", "--is-ancestor", revision, old["revision"]],
                                    cwd=ROOT, stderr=subprocess.DEVNULL, timeout=30)
            if result.returncode != 1:
                raise ValueError("rollback needs a historical index")
    if rollback:
        if not previous:
            raise ValueError("missing pre-rollback record")
        original = json.loads(read(rollback), object_pairs_hook=unique)
        validate_record(original, rules=policies(revision))
        check_rollback(original, record)
    if strict or "profile" in record or rollback or framework != ROOT:
        if "profile" not in record:
            raise ValueError("missing release selection")
        def clean():
            return head() == revision and not subprocess.check_output(
                ["git", "status", "--porcelain", "--untracked-files=all"], cwd=framework,
                stderr=subprocess.DEVNULL, timeout=30)
        if not clean():
            raise ValueError("expected a clean framework")
        resolved(record, path.with_name("Cargo.toml"), framework)
        if (not clean() or lock != read(path.with_name("Cargo.lock")) or
                manifest != tomllib.loads(read(path.with_name("Cargo.toml")).decode())):
            raise ValueError("inputs changed during resolution")
        print("Frozen product dependency graph matches selection (not build evidence)")
    else:
        print("Downstream declarations match HEAD, bin, rules and product lock (not build evidence)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--index", type=Path)
    parser.add_argument("--bin")
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--resolved", action="store_true")
    parser.add_argument("--rollback", type=Path)
    parser.add_argument("--framework", type=Path, default=ROOT)
    args = parser.parse_args()
    if not any((args.index, args.bin, args.previous, args.resolved, args.rollback, args.framework != ROOT)):
        if __package__:
            from .sdk_probe import sdk_switch
        else:
            from sdk_probe import sdk_switch
        sdk_switch()
    elif args.index and args.bin:
        try:
            downstream(args.index, args.bin, args.previous, args.resolved, args.rollback, args.framework)
        except (ValueError, KeyError, AttributeError, TypeError, OSError, RecursionError, subprocess.SubprocessError):
            raise SystemExit("invalid downstream declarations or unreadable product inputs") from None
    else:
        parser.error("provide both --index and --bin")
