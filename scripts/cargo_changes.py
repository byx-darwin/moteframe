"""Report Cargo build inputs from two Git blobs, without resolving either graph."""
from collections import Counter, defaultdict
import re
import tomllib


def locked(text):
    packages = defaultdict(dict)
    if text is None:
        return packages
    data = tomllib.loads(text)
    if not isinstance(data.get("package"), list) or not data["package"]:
        raise ValueError("missing locked packages")
    for row in data["package"]:
        if not isinstance(row, dict):
            raise ValueError("invalid package record")
        name, version, source = row["name"], row["version"], row.get("source", "")
        checksum = row.get("checksum")
        dependencies, replacement = row.get("dependencies", []), row.get("replace")
        if (not isinstance(name, str) or not isinstance(version, str)
                or not re.fullmatch(r"[a-zA-Z0-9_-]+", name)
                or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", version)
                or checksum is not None and (not isinstance(checksum, str) or not re.fullmatch("[a-fA-F0-9]{64}", checksum))
                or not isinstance(dependencies, list) or any(not isinstance(d, str) or not d.strip() for d in dependencies)
                or replacement is not None and (not isinstance(replacement, str) or not replacement.strip())
                or not isinstance(source, str) or ("source" in row and not source.strip())
                or (version, source) in packages[name]):
            raise ValueError("invalid or duplicate package identity")
        # Include dependency selections, but never publish private selectors or hashes.
        packages[name][version, source] = (checksum, (tuple(sorted(dependencies)), replacement))
    return packages


def lock_delta(before, after):
    left, right = locked(before), locked(after)

    def public(rows):
        def kind(raw):
            if not raw:
                return "local"
            scheme = raw.partition("+")[0]
            return scheme if scheme in ("registry", "sparse", "git", "path") else "other"
        return [dict(version=v, source=kind(s)) for v, s in sorted(rows)]

    result = {}
    for name in sorted(left.keys() | right.keys()):
        old, new = left[name], right[name]
        unchanged = {k for k in old.keys() & new.keys() if old[k] == new[k]}
        a, b = ({k: v for k, v in rows.items() if k not in unchanged} for rows in (old, new))
        if not a and not b:
            continue
        common = a.keys() & b.keys()

        # Keep version associations when a package moves between registries.
        # For upgrades with no common version, compare by retained source.
        retained = {v for v, _ in a} & {v for v, _ in b}

        def changed(value):
            def selections(rows):
                versions, sources = defaultdict(Counter), defaultdict(Counter)
                for key in rows:
                    v, origin = key
                    group = versions[v] if v in retained else sources[origin]
                    group[value(rows, key)] += 1
                return versions, sources

            if any(value(a, k) != value(b, k) for k in common):
                return True
            if Counter(value(a, k) for k in a) != Counter(value(b, k) for k in b):
                return True
            old_versions, old_sources = selections(a)
            new_versions, new_sources = selections(b)
            return old_versions != new_versions or any(
                old_sources[k] != new_sources[k] for k in old_sources.keys() & new_sources.keys())

        result[name] = dict(before=public(a), after=public(b),
                            source_changed=changed(lambda rows, k: k[1]),
                            checksum_changed=changed(lambda rows, k: rows[k][0]),
                            dependencies_changed=changed(lambda rows, k: rows[k][1]))
    return result


def inputs(text):
    doc = tomllib.loads(text) if text is not None else {}
    workspace = doc.get("workspace", {})
    result = {}
    for name, table, fields in (
            ("package", doc.get("package", {}), ("edition", "rust-version", "resolver", "build", "links",
                                               "workspace", "default-run", "autobins", "autolib", "autoexamples", "autotests", "autobenches")),
            ("lib", doc.get("lib", {}), ("path", "edition", "crate-type", "proc-macro", "name", "test", "doctest")),
            ("workspace", workspace, ("resolver", "members", "default-members", "exclude")),
            ("workspace.package", workspace.get("package", {}), ("edition", "rust-version"))):
        for field in fields:
            if field in table:
                result[name+"."+field] = table[field]
    for kind in ("bin", "example", "bench", "test"):
        for entry in doc.get(kind, []):
            for prop in ("test", "edition", "bench", "harness", "proc-macro", "crate-type"):
                if prop in entry:
                    result[f"{kind}.{entry['name']}.{prop}"] = entry[prop]
    for name in ("patch", "replace"):
        if name in doc:
            result[name] = doc[name]
    return result


def build_delta(before, after):
    old, new = inputs(before), inputs(after)

    def display(key, value):
        if value is None or type(value) is bool:
            return value
        if key.endswith((".edition", ".resolver", ".rust-version")):
            if value == {"workspace": True}:
                return "workspace"
            if isinstance(value, str) and re.fullmatch(r"[0-9]{1,4}(?:\.[0-9]+){0,2}", value):
                return value
        return "redacted"

    return {k: dict(before=display(k, old.get(k)), after=display(k, new.get(k)))
            for k in sorted(old.keys() | new.keys()) if old.get(k) != new.get(k)}
