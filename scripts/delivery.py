"""Offline dependency ordering, synthetic SDK switching and consumer policy checks."""
import argparse
from collections import deque
from datetime import date
import graphlib
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

if __package__:
    from . import cargo_changes
    from .arm_image import PLATFORMS, arm_contract, check_elf
    from .contract_review import label, unique
else:
    import cargo_changes
    from arm_image import PLATFORMS, arm_contract, check_elf
    from contract_review import label, unique

ROOT = Path(__file__).resolve().parents[1]


def git_env():
    """Bind Git to the checkout selected by cwd, even inside a commit hook."""
    # A linked hook exports its administrative directory. Even a main checkout
    # can export an absolute index. Neither belongs to a product or a fixture.
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_OPTIONAL_LOCKS="0",
               GIT_ALLOW_PROTOCOL="", GIT_NO_LAZY_FETCH="1", GIT_TERMINAL_PROMPT="0")
    return env


def git_output(folder, *args, text=True):
    return subprocess.check_output(["git", "--no-replace-objects", *args], cwd=folder,
                                   env=git_env(), stderr=subprocess.DEVNULL, text=text, timeout=30)


def required_paths(graph, active):
    """Trace a missing dependency from the nearest selected root, including cyclic graphs."""
    indirect = {v for name in active for v in graph[name].get("requires", [])}
    remaining = set(active)
    paths = deque((name,) for name in sorted(active - indirect))
    while paths or remaining:
        path = paths.popleft() if paths else (min(remaining),)
        name = path[-1]
        if name not in active:
            raise ValueError("missing dependency: " + " -> ".join(path) +
                             "; select the dependency or disable its consumer")
        if name in remaining:
            remaining.remove(name)
            paths.extend((*path, item) for item in sorted(graph[name].get("requires", [])))


def startup(graph, selected):
    """Audit a resolved selection. Never add Cargo features or implicitly order them."""
    active = set(selected)
    if not active or len(active) != len(selected) or not active <= graph.keys():
        raise ValueError("invalid module selection")
    owners = {}
    edges = {}
    for name in sorted(active):
        label(name)
        spec = graph[name]
        for kind, values in spec.items():
            if (kind not in {"requires", "after", "needs", "provides", "excludes", "pins"}
                    or not isinstance(values, list) or len(set(values)) != len(values)):
                raise ValueError("invalid module field")
            for value in values:
                label(value)
            if kind in {"requires", "after", "excludes"} and not set(values) <= graph.keys():
                raise ValueError(f"{name}: unknown {kind} module {min(set(values) - graph.keys())}")
        conflicts = active.intersection(spec.get("excludes", []))
        if conflicts:
            raise ValueError(f"{name} excludes {min(conflicts)}; select only one")
        for kind in ("provides", "pins"):
            for value in spec.get(kind, []):
                if (kind, value) in owners:
                    other = owners[kind, value]
                    raise ValueError(f"{kind} {value}: duplicate owners {other} and {name}; select one owner")
                owners[kind, value] = name
        edges[name] = sorted(active.intersection(spec.get("after", [])))
    required_paths(graph, active)
    order = list(graphlib.TopologicalSorter(edges).static_order())
    ready = {}
    for name in order:
        ready[name] = set(edges[name])
        for dep in edges[name]:
            ready[name].update(ready[dep])
    for name in order:
        for capability in graph[name].get("needs", []):
            provider = owners.get(("provides", capability))
            if provider is None:
                raise ValueError(f"{name} needs {capability}; select a provider")
            if provider == name:
                raise ValueError(f"{name} needs its own {capability}; split the provider or remove the self-dependency")
            if name in ready[provider]:
                raise ValueError(f"{name} needs {capability} from {provider}; remove the reverse ordering first")
            if provider not in ready[name]:
                raise ValueError(f"{name} needs {capability}; start {provider} before {name} using after")
    return order


def policy_documents(revision):
    if revision != "HEAD" and not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("invalid framework revision")

    def git(*args):
        return git_output(ROOT, *args)

    if git("cat-file", "-t", revision).strip() != "commit":
        raise ValueError("expected a framework commit")
    return [(Path(entry), git("show", revision + ":" + entry))
                      for entry in git("ls-tree", "-r", "--name-only", revision, "--", "docs/standards").splitlines()
                      if Path(entry).parent == Path("docs/standards") and entry.endswith(".md")]


def policies(revision="HEAD"):
    return policy_map(policy_documents(revision))


# Reviewed current contract, independent of the text being checked. Keep the
# historical reader tolerant of revisions with a different policy inventory.
POLICIES = {
    key: (source, level)
    for source, levels in {
        "downstream.md": {"必须": "DS-01 DS-02 DS-04", "建议": "DS-03", "可选": "DS-05"},
        "hal-contract.md": {"必须": "HAL-01 HAL-02 HAL-03"},
        "module-design.md": {"必须": "MOD-01 MOD-03 MOD-04 MOD-06 MOD-07 MOD-08 MOD-09 MOD-10",
                             "建议": "MOD-02", "可选": "MOD-05"},
        "runtime-safety.md": {"必须": "RT-01 RT-02 RT-03 RT-04 RT-05 RT-07 RT-08 RT-09", "建议": "RT-06"},
        "rust-coding.md": {"必须": "RS-01 RS-02 RS-03 RS-05 RS-06 RS-07", "建议": "RS-04"},
    }.items() for level, keys in levels.items() for key in keys.split()
}


# A real but unrelated Make target must not become a verification instruction.
EVIDENCE_ENTRIES = {
    key: entry
    for entry, keys in {
        "make check": "RS-01", "make doc": "RS-02", "make callback-miri": "RS-03",
        "make test": "RS-04", "make sdk-switch": "RS-05 RS-07",
        "make assurance": "RS-06 MOD-01 MOD-07 MOD-09",
        "make guide-tests": "RT-02 HAL-02 HAL-03",
        "make power-replay": "RT-03 RT-05 RT-07 RT-08 RT-09 MOD-03 MOD-08",
        "make external-product": "MOD-04 DS-03", "make firmware-summary": "MOD-05",
        "scripts/device_profiles.py": "RT-01", "scripts/contract_review.py": "RT-04",
        "scripts/profile_budget.py": "RT-06 MOD-10", "scripts/acceptance.py": "MOD-06",
        "scripts/delivery.py": "MOD-02 HAL-01 DS-01 DS-02 DS-04 DS-05",
    }.items() for key in keys.split()
}


EVIDENCE_METHODS = {
    key: frozenset(modes.split("、"))
    for modes, keys in {
        "自动检查、源码评审": "RS-01 RS-02 RS-06 MOD-01 MOD-02 MOD-07 MOD-10 DS-01 DS-02 DS-04 DS-05",
        "源码评审、离线回放": "RS-03 RS-04 RT-04",
        "离线回放": "RS-05 RT-02 RT-08 RT-09 MOD-04 MOD-08 DS-03",
        "离线回放、实板验证": "RS-07 RT-03 RT-05 RT-07 MOD-03 HAL-02 HAL-03",
        "源码评审、实板验证": "RT-01 HAL-01",
        "实板验证": "RT-06",
        "自动检查": "MOD-05 MOD-06 MOD-09",
    }.items() for key in keys.split()
}


def route_rows(text, *, historical=False):
    """Parse the table as data, including references to retired verification tools."""
    if __package__:
        from .check_skills import markdown, MASK
    else:
        from check_skills import markdown, MASK
    visible = [line.replace(MASK, "").strip() for kind, line in markdown(text, keep_code=True) if kind is None]
    headings = [i for i, line in enumerate(visible) if line == "## 条款验收方式"]
    if historical and not headings:
        return {}
    start, = headings
    routes = {}
    for line in visible[start+1:]:
        if line.startswith("#"):
            break
        if not line.startswith("|") or line in ("| 条款 | 方式 | 核对入口 | 验收依据 |", "| --- | --- | --- | --- |"):
            continue
        match = re.fullmatch(r"\| `([A-Z]+-\d\d)` \| ([^|]+) \| `([^`|]+)` \| ([^|]+) \|", line)
        if not match:
            raise ValueError("malformed clause evidence row")
        key, modes, entry, criterion = match.groups()
        kinds = modes.split("、")
        if (key in routes or len(kinds) != len(set(kinds)) or not all(k.strip() for k in kinds)
                or not entry.strip() or not criterion.strip()):
            raise ValueError("duplicate or incomplete clause evidence")
        routes[key] = (sorted(kinds), entry, criterion.strip())
    return routes


def evidence_routes(text):
    """Validate only the live checklist against the current checkout."""
    routes = route_rows(text)
    targets = set(re.findall(r"^([a-z][a-z0-9-]*):", (ROOT/"Makefile").read_text(), re.M))
    for key, (kinds, entry, _) in routes.items():
        if EVIDENCE_ENTRIES.get(key) != entry or set(kinds) != EVIDENCE_METHODS.get(key):
            raise ValueError("unexpected clause evidence route")
        if entry.startswith("make "):
            if entry[5:] not in targets:
                raise ValueError("unknown verification target")
        elif not (re.fullmatch(r"scripts/[a-z_]+\.py", entry) and (ROOT/entry).is_file()):
            raise ValueError("unknown verification script")
    if not routes.keys() == POLICIES.keys() == EVIDENCE_ENTRIES.keys() == EVIDENCE_METHODS.keys():
        raise ValueError("missing or unknown clause evidence route")
    return routes


def verify_policies(documents, expected=POLICIES):
    documents = list(documents)
    actual = clause_details(documents, strict=True)
    changed = {k for k, (source, level, content) in actual.items()
               if expected.get(k) != (source, level) or not content}
    changed.update(expected.keys() - actual.keys())
    if changed:
        raise ValueError("review clause IDs, locations, levels and content: "+", ".join(sorted(changed)))
    if expected is POLICIES:
        index, = [text for path, text in documents if path.name == "verification.md"]
        evidence_routes(index)


def policy_map(documents):
    return {key: parts[0] for key, parts in clause_details(documents).items()}


def clause_details(documents, *, strict=False):
    """Numbered prose through the next clause or heading, excluding fenced examples."""
    if __package__:
        from .check_skills import INLINE, MASK, markdown
    else:
        from check_skills import INLINE, MASK, markdown
    result = {}
    for path, text in documents:
        current = None
        for kind, line in markdown(text, keep_code=True):
            if kind is not None:
                continue
            line = line.replace(MASK, " ").rstrip()
            if "`" in INLINE.sub("", line):
                raise ValueError("use single-line inline code in standards")
            match = re.match(r"^(?:## |\| |(?:- )?\*\*)([A-Z]+-\d\d)\b", line)
            if strict and not match and re.match(
                    r"^\s*(?:#{1,6}\s+|\|\s*|[-+*]\s+|\d+[.)]\s+)?(?:\*\*)?[A-Za-z]+-\d", line):
                raise ValueError("malformed policy ID")
            if match:
                if strict and line.startswith("|"):
                    cells = line.strip("|").split("|")
                    if len(cells) < 2 or not all(cell.strip() for cell in cells):
                        raise ValueError("empty clause table cell")
                current = match[1]
                if current in result:
                    raise ValueError("ambiguous policy")
                result[current] = [path.name, "", []]
                line = line[match.end():].lstrip()
            elif re.match(r"^ {0,3}#{1,6}(?:\s|$)", line):
                current = None
            if not current or not line.strip():
                continue
            parts = result[current]
            if not parts[2] and not parts[1]:
                level = re.match(r"(?:\*\*)?(必须|建议|可选|MUST|SHOULD|MAY)(?=\*\*|\s|$)", line)
                if level:
                    parts[1] = level[1]
                    line = line[level.end():].removeprefix("**").strip()
            if line:
                parts[2].append(line.strip())
    return result


def split_links(lines):
    """Keep labels, code and line boundaries. Only simple inline link targets are metadata."""
    targets = []
    def replace(match):
        if match[1] is None:
            return match[0]
        targets.append(match[2])
        return match[1]+"()"
    pattern = re.compile(r"(?<![!\\])(\[[^\[\]`\n]+\])\(([^()\s`]+)\)")
    if __package__:
        from .check_skills import INLINE
    else:
        from check_skills import INLINE
    def prose(line):
        start, result = 0, []
        for span in INLINE.finditer(line):
            result.extend((pattern.sub(replace, line[start:span.start()]), span[0]))
            start = span.end()
        return "".join(result) + pattern.sub(replace, line[start:])
    return [prose(line) for line in lines], targets


def policy_changes(before, after):
    old, new = clause_details(before), clause_details(after)
    shared = sorted(old.keys() & new.keys())
    report = dict(added=sorted(new.keys()-old.keys()), removed=sorted(old.keys()-new.keys()))
    for i, field in enumerate(("moved", "level")):
        report[field] = [key for key in shared if old[key][i] != new[key][i]]
    report.update(text=[], links=[])
    for key in shared:
        a, b = split_links(old[key][2]), split_links(new[key][2])
        for index, field in enumerate(("text", "links")):
            if a[index] != b[index]:
                report[field].append(key)
    return report


def evidence_changes(before, after):
    def historical(documents):
        tables = [text for path, text in documents if path.name == "verification.md"]
        if not tables:
            return {}
        text, = tables
        return route_rows(text, historical=True)

    old, new = historical(before), historical(after)
    shared = sorted(old.keys() & new.keys())
    report = dict(added=sorted(new.keys()-old.keys()), removed=sorted(old.keys()-new.keys()))
    for i, field in enumerate(("methods", "entry", "criterion")):
        report[field] = [key for key in shared if old[key][i] != new[key][i]]
    return report


def manifest_at(revision, name):
    if not git_output(ROOT, "ls-tree", "-z", revision, "--", ":(literal)"+name):
        return None
    return git_output(ROOT, "show", revision+":"+name)


def manifest_features(text):
    """Compare declared edges only. Do not resolve or execute an old checkout."""
    import tomllib

    def names(values):
        if not isinstance(values, list) or any(not isinstance(v, str) for v in values):
            raise ValueError("expected a Cargo feature list")
        return sorted(values)

    if text is None:
        return None, {}, {}, {}, {}, {}, {}
    manifest = tomllib.loads(text)
    features = {name: names(values) for name, values in manifest.get("features", {}).items()}
    tables = [("", manifest), ("workspace.", manifest.get("workspace", {}))]
    tables.extend((f"target.{target}.", table) for target, table in manifest.get("target", {}).items())
    dependencies, inputs, paths = {}, {}, {}
    for prefix, table in tables:
        for kind in ("dependencies", "build-dependencies", "dev-dependencies"):
            for name, spec in table.get(kind, {}).items():
                if isinstance(spec, str):
                    spec = {"version": spec}
                dep = prefix+kind+"."+name
                # Private selectors are only compared in memory. Do not export a path,
                # URL, registry name, raw revision or a hash of any of these values.
                source = next((k for k in ("workspace", "git", "path", "registry", "registry-index")
                               if k in spec), "default-registry")
                selector = {k: spec[k] for k in ("path", "registry", "registry-index", "git", "rev", "tag", "branch")
                            if k in spec}
                inputs[dep] = (spec.get("version"), source, selector, spec.get("package", name))
                if kind == "dev-dependencies":
                    continue
                dependencies[dep] = {
                    "package": spec.get("package", name), "workspace": spec.get("workspace", False),
                    "optional": spec.get("optional", False), "features": names(spec.get("features", [])),
                    "default-features": spec.get("default-features", None if spec.get("workspace") else True),
                }
    entries = {}
    for kind in ("bin", "example", "test", "bench"):
        for item in manifest.get(kind, []):
            key = kind + "." + item["name"]
            if key in entries:
                raise ValueError("duplicate Cargo target")
            entries[key] = names(item.get("required-features", []))
            paths[key] = item.get("path")
    profiles = manifest.get("profile", {})
    return features.get("default", []), features, dependencies, entries, inputs, paths, profiles


RELEASE_KEYS = ("opt-level", "lto", "codegen-units", "panic")
IMAGE_KEYS = RELEASE_KEYS + ("debug", "debug-assertions", "overflow-checks", "strip",
                             "incremental", "split-debuginfo", "rpath")


def profile_delta(old, new, keys=IMAGE_KEYS):
    """Emit only recognized settings. Keep Cargo paths and raw selectors private."""
    def safe(key, value):
        if key == "opt-level" and (type(value) is int and 0 <= value <= 3 or value in ("s", "z")):
            return value
        if key == "lto" and (type(value) is bool or value in ("off", "thin", "fat")):
            return value
        if key == "codegen-units" and type(value) is int and value > 0:
            return value
        if key == "panic" and value in ("abort", "unwind"):
            return value
        if key == "debug" and (type(value) is bool or type(value) is int and 0 <= value <= 2
                               or value in ("none", "limited", "full", "line-directives-only", "line-tables-only")):
            return value
        if key == "strip" and (type(value) is bool or value in ("none", "symbols", "debuginfo")):
            return value
        if key == "split-debuginfo" and value in ("off", "packed", "unpacked"):
            return value
        if key in ("debug-assertions", "overflow-checks", "incremental", "rpath") and type(value) is bool:
            return value
        return None if value is None else "redacted"

    result = {}
    for key in keys:
        a, b = old.get(key), new.get(key)
        if type(a) is not type(b) or a != b:
            result[key] = dict(before=safe(key, a), after=safe(key, b))
    return result


def declared_profile(profiles, name):
    """Fold declared layers only. No Cargo defaults, workspace lookup or target selection."""
    builtin = {"bench": "release", "test": "dev", "release": None, "dev": None}
    chain = []
    while name is not None:
        if (not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_-]+", name)
                or name in chain or (name not in builtin and name not in profiles)):
            raise ValueError("invalid Cargo profile ancestry")
        chain.append(name)
        table = profiles.get(name, {})
        if not isinstance(table, dict) or name not in builtin and "inherits" not in table:
            raise ValueError("missing Cargo profile or parent")
        name = table.get("inherits", builtin.get(name))
    settings, packages, build = {}, {}, {}
    for key in reversed(chain):
        table = profiles.get(key, {})
        settings.update({k: table[k] for k in IMAGE_KEYS if k in table})
        build.update(table.get("build-override", {}))
        for package, spec in table.get("package", {}).items():
            packages.setdefault(package, {}).update(spec)
    return {"inherits": list(reversed(chain[1:])), "settings": settings, "build-override": build, "packages": packages}


def changed_profiles(old, new):
    result = {}
    for name in sorted(old.keys() | new.keys()):
        before, after = [declared_profile(t, name) if name in t else {} for t in (old, new)]
        change = {}
        if before.get("inherits") != after.get("inherits"):
            change["inherits"] = dict(before=before.get("inherits"), after=after.get("inherits"))
        for field in ("settings", "build-override"):
            delta = profile_delta(before.get(field, {}), after.get(field, {}))
            if delta:
                change[field] = delta
        previous, current = before.get("packages", {}), after.get("packages", {})
        for i, package in enumerate(sorted(previous.keys() | current.keys()), 1):
            delta = profile_delta(previous.get(package, {}), current.get(package, {}))
            if delta:
                label = package if re.fullmatch(r"\*|[A-Za-z0-9_-]+", package) else f"redacted #{i}"
                change.setdefault("packages", {})[label] = delta
        if change:
            result[name] = change
    return result


def changed_inputs(old, new):
    def public(item):
        if item is None:
            return None
        version, source, _, _ = item
        if version is not None and not re.fullmatch(r"[0-9.*^<>=~,\s]+(?:-[a-zA-Z0-9.-]+)?(?:\+[a-zA-Z0-9.-]+)?", version):
            version = "redacted"
        return {"version": version, "source": source}

    result = {}
    for name, delta in changed_edges(old, new).items():
        a, b = delta["before"], delta["after"]
        result[name] = dict(before=public(a), after=public(b),
                            source_changed=a is None or b is None or a[1:3] != b[1:3],
                            package_changed=a is None or b is None or a[3] != b[3],
                            version_changed=a is None or b is None or a[0] != b[0])
    return result


def changed_edges(old, new):
    return {key: dict(before=old.get(key), after=new.get(key))
            for key in sorted(old.keys() | new.keys()) if old.get(key) != new.get(key)}


def default_closure(features):
    pending, seen = ["default"], set()
    while pending:
        key = pending.pop()
        if key in features and key not in seen:
            seen.add(key)
            pending.extend(features[key])
    return seen


def default_dependencies(manifest):
    """Local candidates only. A weak dep?/feature does not itself activate dep."""
    _, features, dependencies, *_ = manifest
    enabled = set()
    for key in default_closure(features):
        for edge in features[key]:
            if edge.startswith("dep:"):
                enabled.add(edge[4:])
            elif "/" in edge:
                name = edge.split("/", 1)[0]
                if not name.endswith("?"):
                    enabled.add(name)
            elif edge not in features:
                enabled.add(edge)  # implicit feature of an optional dependency
    return {name for name, spec in dependencies.items()
            if not name.startswith("workspace.") and
            (not spec["optional"] or name.rsplit(".", 1)[-1] in enabled)}


def review_scope(files, before, after):
    """Conservative manual review list. A changed source is not necessarily an API break."""
    result = dict(standards=[], tools=[], interface_candidates=[], platform_inputs=[], manifests=[],
                  defaults={}, forwarding={}, entries={}, dependency_inputs={}, entry_paths={}, release_profiles={},
                  build_profiles={}, build_inputs={}, locked_packages={}, other=[])

    files = sorted(files)
    for name in files:
        path = Path(name)
        if name.startswith("docs/standards/"):
            result["standards"].append(name)
        if (name.startswith((".github/workflows/", "scripts/", ".agents/skills/"))
                or (name.startswith("devices/") and ("tools" in path.parts or "scripts" in path.parts
                                                     or path.suffix in {".sh", ".py", ".swift"}))
                or ".cargo" in path.parts or path.name in {".gitleaks.toml",
                    "Makefile", "AGENTS.md", "embedded-skills.lock.json", "rust-toolchain", "rust-toolchain.toml",
                    "build.rs", "rustfmt.toml", ".rustfmt.toml", "clippy.toml", ".clippy.toml",
                    ".pre-commit-config.yaml", "deny.toml", ".typos.toml"}):
            result["tools"].append(name)
        if (name.startswith(("crates/", "devices/")) and "tests" not in path.parts
                and (path.suffix in {".h", ".hpp"} or path.suffix == ".rs" and path.name != "build.rs")):
            result["interface_candidates"].append(name)
        if name.startswith("devices/") and path.suffix.lower() in {".c", ".s", ".x", ".ld", ".h", ".inc"}:
            result["platform_inputs"].append(name)
        if path.name in ("Cargo.toml", "Cargo.lock"):
            result["manifests"].append(name)
            blobs = [manifest_at(rev, name) for rev in (before, after)]
            if path.name == "Cargo.lock":
                delta = cargo_changes.lock_delta(*blobs)
                if delta:
                    result["locked_packages"][name] = delta
                continue
            build = cargo_changes.build_delta(*blobs)
            if build:
                result["build_inputs"][name] = build
            old, new = map(manifest_features, blobs)
            if old[0] != new[0]:
                result["defaults"][name] = dict(before=old[0], after=new[0])
            profiles = changed_profiles(old[6], new[6])
            if profiles:
                result["build_profiles"][name] = profiles
            release = profile_delta(old[6].get("release", {}), new[6].get("release", {}), RELEASE_KEYS)
            if release:
                result["release_profiles"][name] = release
            inputs = changed_inputs(old[4], new[4])
            if inputs:
                result["dependency_inputs"][name] = inputs
            paths = sorted(k for k in old[5].keys() | new[5].keys() if old[5].get(k) != new[5].get(k))
            if paths:
                result["entry_paths"][name] = paths
            entries = changed_edges(old[3], new[3])
            if entries:
                result["entries"][name] = entries
            links = changed_edges(old[1], new[1])
            deps = changed_edges(old[2], new[2])
            if links or deps:
                reachable = default_closure(old[1]) | default_closure(new[1])
                enabled = default_dependencies(old) | default_dependencies(new)
                result["forwarding"][name] = dict(
                    features=links, dependencies=deps, default_reachable=sorted(reachable & links.keys()),
                    default_dependencies=sorted(enabled & deps.keys()))
    classified = {p for entries in result.values() for p in entries}
    result["other"] = sorted(set(files)-classified)
    return result


def compare_policies(before, after):
    old, new = policy_documents(before), policy_documents(after)
    changes = policy_changes(old, new)
    # Treat renames as removal plus addition to show both ends of a moved API.
    paths = git_output(ROOT, "diff", "--no-ext-diff", "--no-renames",
                       "--name-only", "-z", before, after, "--", text=False)
    files = [part.decode() for part in paths.split(b"\0") if part]
    review = review_scope(files, before, after)
    review["evidence_routes"] = evidence_changes(old, new)
    print(json.dumps(dict(before=before, after=after, changes=changes, review=review), sort_keys=True))
    return changes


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


def artifact_fields(item):
    fields = {"product_revision", "source", "runtime", "chip", "board", "budget_sha256",
              "elf_sha256", "flash", "static_ram", "msp", "tasks"}
    if not isinstance(item, dict) or item.get("runtime") not in ("bare", "freertos"):
        raise ValueError("invalid product runtime")
    label(item.get("board"))
    label(item.get("chip"))
    if not re.fullmatch("[0-9a-f]{64}", label(item.get("budget_sha256"))):
        raise ValueError("invalid product budget digest")
    if item["runtime"] == "freertos":
        fields.add("task_symbols")
        names = item.get("task_symbols")
        if not isinstance(names, list) or not names or sorted(set(map(label, names))) != names:
            raise ValueError("missing or duplicate task stack symbols")
    if (set(item) != fields or not re.fullmatch("[0-9a-f]{40}", label(item["product_revision"]))
            or not re.fullmatch("[0-9a-f]{64}", label(item["elf_sha256"]))
            or not isinstance(item["source"], str)
            or not re.fullmatch(r"(?:[A-Za-z0-9_][\w.-]*/)*[A-Za-z0-9_][\w.-]*\.rs", item["source"])
            or any(type(item[k]) is not int or not 0 <= item[k] < 2**32
                   for k in ("flash", "static_ram", "msp", "tasks"))
            or not item["flash"] or not item["msp"] or bool(item["tasks"]) != ("task_symbols" in item)):
        raise ValueError("invalid product artifact")


def product_checkout(folder, artifact):
    def git(*args):
        return git_output(folder, *args).strip()

    source = folder.resolve() / artifact["source"]
    if (source.resolve() != source or not source.is_file()
            or git("rev-parse", "HEAD") != artifact["product_revision"]
            or git("status", "--porcelain", "--untracked-files=all")
            or not git("ls-files", "--error-unmatch", "--", "Cargo.toml", "Cargo.lock", artifact["source"])):
        raise ValueError("unmatched product checkout")


# Supported XIP conventions, independent of the downstream budget inventory.
def runtime_contract(runtime, claimed, found, kernel):
    idle = [n for n in found if ("_"+n).endswith(("_idle_stack", "_idle_task_stack"))]
    if (runtime not in ("bare", "freertos") or (runtime == "freertos") != kernel
            or bool(found) != kernel or sorted(found) != sorted(claimed)
            or len(set(found)) != len(found)
            or (kernel and len(idle) != 1)):
        raise ValueError("unverified runtime or static task stacks; manual review required")


def image_identity(elf, table, chip, target, runtime, tasks):
    check_elf(elf, chip, target)
    kernel = {"xTaskCreateStatic", "vTaskStartScheduler"}
    functions = set()
    found = []
    stacks = ".freertos_stacks" if elf.get_section_by_name(".freertos_stacks") is not None else ".bss"
    for symbol in table.iter_symbols():
        name, index = symbol.name, symbol["st_shndx"]
        if index == "SHN_UNDEF":
            continue
        is_function = name in kernel
        if not is_function and symbol["st_info"]["type"] != "STT_OBJECT":
            continue
        if not is_function and not name.endswith("_stack"):
            if "_stack." in name:
                raise ValueError("ambiguous task stack suffix; manual review required")
            continue
        if not isinstance(index, int):
            raise ValueError("expected a section-backed runtime symbol")
        section = elf.get_section(index)
        if is_function:
            # Cortex-M function symbols carry a Thumb state bit.
            start = symbol["st_value"] & ~1
            if (name in functions or symbol["st_info"]["type"] != "STT_FUNC"
                    or section["sh_flags"] & 6 != 6 or section["sh_type"] != "SHT_PROGBITS"
                    or not section["sh_addr"] <= start < start + symbol["st_size"] <= section["sh_addr"] + section["sh_size"]):
                raise ValueError("invalid FreeRTOS function section")
            functions.add(name)
        else:
            if index != elf.get_section_index(stacks) or section["sh_flags"] & 3 != 3:
                raise ValueError("invalid task stack section")
            found.append(name)
    if functions and functions != kernel:
        raise ValueError("incomplete FreeRTOS markers; manual review required")
    runtime_contract(runtime, tasks, found, functions == kernel)


def linked_bytes(blob, task_symbols, *, chip, target, runtime):
    """Optional private Cortex-M XIP convention. No product code is executed."""
    from io import BytesIO
    from elftools.elf.elffile import ELFFile

    elf = ELFFile(BytesIO(blob))
    if (elf["e_machine"] != "EM_ARM" or elf["e_type"] != "ET_EXEC"
            or elf.elfclass != 32 or not elf.little_endian):
        raise ValueError("expected a linked ARM image")
    loads = sorted((s["p_paddr"], s["p_filesz"]) for s in elf.iter_segments()
                   if s["p_type"] == "PT_LOAD" and s["p_filesz"])
    if not loads or any(a+n != b for (a, n), (b, _) in zip(loads, loads[1:])):
        raise ValueError("expected one contiguous load image")
    table = elf.get_section_by_name(".symtab")
    image_identity(elf, table, chip, target, runtime, task_symbols)

    import sys
    if not __package__:
        sys.path.insert(0, str(ROOT))
    from devices.scripts.firmware_budget import mapped_region

    symbols = {}
    for name in ["__stack_bottom", "__stack_top", *task_symbols]:
        entry, = table.get_symbol_by_name(name)
        symbols[name] = entry
    image_end = loads[-1][0]+loads[-1][1]
    if not 0 < loads[0][0] < image_end <= 0x20000000:
        raise ValueError("unsupported flash layout")
    mapped_region(elf, loads[0][0], image_end, 0x20000000, 0x40000000, symbols, task_symbols)
    data, bss = (elf.get_section_by_name(n) for n in (".data", ".bss"))
    begin, end = data["sh_addr"], bss["sh_addr"]+bss["sh_size"]
    bottom, top = (symbols[n]["st_value"] for n in ("__stack_bottom", "__stack_top"))
    separate = elf.get_section_by_name(".freertos_stacks")
    area = separate if separate is not None else bss
    cursor = area["sh_addr"]
    limit = cursor + area["sh_size"]
    if separate is not None and not end <= cursor <= limit <= bottom:
        raise ValueError("invalid stack section")
    total = 0
    for address, size in sorted((symbols[n]["st_value"], symbols[n]["st_size"]) for n in task_symbols):
        if not size or not cursor <= address < address+size <= limit:
            raise ValueError("invalid task reservation")
        cursor = address+size
        total += size
    if separate is not None and total != separate["sh_size"]:
        raise ValueError("incomplete stack inventory")
    return dict(flash=sum(size for _, size in loads), static_ram=end-begin,
                msp=top-bottom, tasks=total, elf_sha256=digest(blob))


def product_limits(record, policy):
    """Require an independently reviewed inventory even when stacks share .bss."""
    name, item = record["bin"], record["artifact"]
    if not isinstance(policy, dict) or set(policy) != {name} or not isinstance(policy[name], dict):
        raise ValueError("product profile mismatch")
    limits = policy[name].copy()
    expected = dict(**record["profile"], chip=item["chip"], board=item["board"], source=item["source"],
                    runtime=item["runtime"], task_symbols=item.get("task_symbols", []))
    if limits.pop("inventory", None) != expected:
        raise ValueError("missing or different product inventory")
    return {name: limits}


def check_image_target(target):
    """Only the ARM32 little-endian bare-metal layout is supported by linked_bytes."""
    try:
        cfg = subprocess.check_output(["rustc", "--print", "cfg", "--target", label(target)],
                                      cwd=ROOT, stderr=subprocess.DEVNULL, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError) as exc:
        raise ValueError("unable to resolve product target") from exc
    required = {'target_arch="arm"', 'target_pointer_width="32"', 'target_endian="little"', 'target_os="none"'}
    if not required <= set(cfg.splitlines()):
        raise ValueError("target incompatible with bare-metal little-endian ARM32 ELF")


def check_artifact(record, elf, budget):
    if __package__:
        from .acceptance import product, load
    else:
        from acceptance import product, load
    item = record["artifact"]
    check_image_target(record["profile"]["target"])
    if not elf.is_file() or elf.is_symlink() or elf.stat().st_size > 64*1024*1024:
        raise ValueError("invalid product ELF")
    blob = elf.read_bytes()
    if digest(blob) != item["elf_sha256"]:
        raise ValueError("wrong product ELF")
    try:
        measured = linked_bytes(blob, item.get("task_symbols", []), chip=item["chip"],
                                target=record["profile"]["target"], runtime=item["runtime"])
    except Exception:
        raise ValueError("unverified product ELF, ABI or task inventory; manual review required") from None
    if any(item[key] != value for key, value in measured.items()):
        raise ValueError("product metrics disagree with ELF")
    policy = load(budget, expected_sha256=item["budget_sha256"])
    product(product_limits(record, policy), {record["bin"]: measured})


def validate_record(record, today=None, rules=None):
    required = {"revision", "lock_sha256", "bin", "rules"}
    if isinstance(record, dict) and "profile" in record:
        selection(record["profile"])
        required.add("profile")
        if "artifact" in record:
            artifact_fields(record["artifact"])
            required.add("artifact")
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


def framework_history(folder, before, after):
    """Prove forward movement. A negative reverse check cannot distinguish forks."""
    if before == after:
        return
    result = subprocess.run(["git", "--no-replace-objects", "merge-base", "--is-ancestor", before, after],
                            cwd=folder, env=git_env(), stderr=subprocess.DEVNULL, timeout=30)
    if result.returncode:
        raise ValueError("framework fast-forward unproven: check history or supply a reviewed rollback")


def product_history(folder, old, new):
    """A pinned framework may stay put while a downstream application rolls back."""
    if "artifact" not in old:
        return
    before = old["artifact"]["product_revision"]
    after = new["artifact"]["product_revision"]
    if before == after:
        return
    result = subprocess.run(["git", "--no-replace-objects", "merge-base", "--is-ancestor", before, after],
                            cwd=folder, env=git_env(), stderr=subprocess.DEVNULL, timeout=30)
    if result.returncode:
        raise ValueError("product fast-forward unproven: recover history or supply --rollback with historical evidence")


def review_update(new, histories, revised, *, rollback=False):
    """Determine obligations first. New decisions must be fresh across every prior clause."""
    validate_record(new)
    fresh = set(revised) & new["rules"].keys()
    decisions, used, closures, replaced = set(), set(), set(), set()
    if rollback:
        fresh.add("DS-02")
    for old in histories:
        validate_record(old)
        if old["bin"] != new["bin"] or not old["rules"].keys() <= new["rules"].keys():
            raise ValueError("review missing product or policy coverage")
        if any(k in old and k not in new for k in ("profile", "artifact")):
            raise ValueError("cannot drop product selection or artifact")
        for rule in old["rules"].values():
            used.add(rule["evidence"])
            if "approval" in rule:
                used.add(rule["approval"])
        changed = any(old.get(k) != new.get(k) for k in ("revision", "lock_sha256", "profile", "artifact"))
        if changed:
            fresh.add("DS-02")
        for key, row in new["rules"].items():
            previous = old["rules"].get(key, {})
            # Inherited clauses outside the decision may return unchanged with their target.
            if (key == "DS-02" or row["mode"] == "exception") and previous.get("evidence") != row["evidence"]:
                replaced.add(key)
            if row["mode"] == "exception":
                fields = ("mode", "source", "scope", "expires", "reason", "protection", "exit", "approval")
                if rollback or changed or key in fresh or any(previous.get(k) != row[k] for k in fields):
                    decisions.add(key)
                continue
            if previous and (previous["scope"] != row["scope"] or
                             previous.get("constraint") is not None and previous["constraint"] != row.get("constraint")):
                raise ValueError("scope or constraint changes require a newly reviewed exception")
            if previous.get("mode") == "exception":
                closures.add(key)
            if row["mode"] == "strengthen" and previous.get("mode") != "strengthen":
                fresh.add(key)
    # A single new run may cover multiple current clauses. Only compare with history.
    for key in sorted(fresh | decisions | closures | replaced):
        if new["rules"][key]["evidence"] in used:
            if key in closures:
                raise ValueError(f"{key}: exception closure requires new evidence")
            if key == "DS-02":
                raise ValueError("DS-02: refresh upgrade or rollback verification evidence")
            raise ValueError(f"{key}: supply new verification evidence")
        if key in decisions and new["rules"][key]["approval"] in used:
            raise ValueError(f"{key}: supply new exception approval")


def upgrade(old, new, *, revised=()):
    review_update(new, (old,), revised)


def check_rollback(original, current, *, previous, revised=()):
    validate_record(original)
    validate_record(current)
    if any(original[field] != current[field] for field in ("revision", "lock_sha256", "bin")):
        raise ValueError("rollback target differs")
    if "profile" in original and original["profile"] != current.get("profile"):
        raise ValueError("rollback profile differs")
    if original.get("artifact") != current.get("artifact"):
        raise ValueError("rollback artifact differs")
    # A rollback is a new decision even if the inputs at A and B are identical.
    review_update(current, (original, previous), revised, rollback=True)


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


def framework_providers(framework):
    """Enumerate the reviewed workspaces, including checkouts predating the runtime."""
    manifests = [framework / "Cargo.toml", framework / "devices/Cargo.toml"]
    runtime = framework / "devices/runtimes/Cargo.toml"
    if runtime.exists():
        manifests.append(runtime)
    providers = {}
    for manifest in manifests:
        raw = subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps", "--frozen",
                                       "--manifest-path", str(manifest)], cwd=ROOT,
                                      stderr=subprocess.DEVNULL, timeout=30)
        for package in json.loads(raw)["packages"]:
            name = package["name"]
            if name in providers:
                raise ValueError("duplicate framework package")
            providers[name] = Path(package["manifest_path"]).resolve()
    return providers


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
    if "artifact" in record and Path(binary["src_path"]).resolve() != manifest.parent.resolve()/record["artifact"]["source"]:
        raise ValueError("wrong product bin source")
    providers = framework_providers(framework)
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
        if key == root:
            continue
        if name in ("mh1902t-rt", "moteframe-runtime-freertos", "mh1902t-uart-irq") and name not in providers:
            raise ValueError("selected runtime unavailable in the reviewed framework")
        if name not in providers:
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


def downstream(path, binary, previous=None, strict=False, rollback=None, framework=ROOT, elf=None, budget=None):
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
        return git_output(framework, "rev-parse", "HEAD").strip()

    revision = head()
    record = json.loads(read(path), object_pairs_hook=unique)
    check_index(record, revision, lock, binary, policies(revision), date.today())
    if ("artifact" in record) != bool(elf) or bool(elf) != bool(budget):
        raise ValueError("provide both ELF and budget for artifact evidence")
    if previous:
        old = json.loads(read(previous), object_pairs_hook=unique)
        validate_record(old, rules=policies(old["revision"]))
        changes = compare_policies(old["revision"], revision)
        revised = set(changes["text"] + changes["level"])
        if not rollback:
            upgrade(old, record, revised=revised)
            product_history(path.parent, old, record)
            framework_history(ROOT, old["revision"], revision)
    if rollback:
        if not previous:
            raise ValueError("missing pre-rollback record")
        original = json.loads(read(rollback), object_pairs_hook=unique)
        validate_record(original, rules=policies(revision))
        check_rollback(original, record, previous=old, revised=revised)
    if strict or "profile" in record or rollback or framework != ROOT:
        if "profile" not in record:
            raise ValueError("missing release selection")
        def clean():
            return head() == revision and not git_output(
                framework, "status", "--porcelain", "--untracked-files=all", text=False)
        if not clean():
            raise ValueError("expected a clean framework")
        if elf:
            product_checkout(path.parent, record["artifact"])
        resolved(record, path.with_name("Cargo.toml"), framework)
        if elf:
            check_artifact(record, elf, budget)
            product_checkout(path.parent, record["artifact"])
        if (not clean() or lock != read(path.with_name("Cargo.lock")) or
                manifest != tomllib.loads(read(path.with_name("Cargo.toml")).decode())):
            raise ValueError("inputs changed during resolution")
        if elf:
            print("Product revision, selected bin, ELF, ABI, runtime and linked budgets matched")
        else:
            print("Frozen product dependency graph matches selection (not build evidence)")
    else:
        print("Downstream declarations match HEAD, bin, rules and product lock (not build evidence)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--policy-diff", nargs=2, metavar=("OLD", "NEW"))
    parser.add_argument("--index", type=Path)
    parser.add_argument("--bin")
    parser.add_argument("--elf", type=Path)
    parser.add_argument("--budget", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--resolved", action="store_true")
    parser.add_argument("--rollback", type=Path)
    parser.add_argument("--framework", type=Path, default=ROOT)
    args = parser.parse_args()
    inputs = (args.index, args.bin, args.previous, args.resolved, args.rollback, args.elf, args.budget, args.framework != ROOT)
    if args.policy_diff:
        if any(inputs) or not all(re.fullmatch("[0-9a-f]{40}", rev) for rev in args.policy_diff):
            parser.error("compare two full commit IDs separately from product admission")
        try:
            compare_policies(*args.policy_diff)
        except (ValueError, KeyError, AttributeError, TypeError, OSError, RecursionError, subprocess.SubprocessError):
            raise SystemExit("Cannot compare the requested framework inputs. Review the selected revisions.") from None
    elif not any(inputs):
        if __package__:
            from .sdk_probe import sdk_switch
        else:
            from sdk_probe import sdk_switch
        sdk_switch()
    elif args.index and args.bin:
        try:
            downstream(args.index, args.bin, args.previous, args.resolved, args.rollback, args.framework, args.elf, args.budget)
        except (ValueError, KeyError, AttributeError, TypeError, OSError, RecursionError, subprocess.SubprocessError):
            raise SystemExit("downstream evidence unverified; manual review required") from None
    else:
        parser.error("provide both --index and --bin")
