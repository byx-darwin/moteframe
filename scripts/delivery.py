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
import tempfile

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


def sdk_switch():
    """Use one Cargo cache. Recompile the selected same-name C header via build.rs."""
    with tempfile.TemporaryDirectory(prefix="mf-sdk-") as tmp:
        work = Path(tmp)
        (work / "src").mkdir()
        (work / "Cargo.toml").write_text('[workspace]\n[package]\nname="switch-probe"\n'
                                        'version="0.1.0"\nedition="2024"\n')
        (work / "src/main.rs").write_text('fn main(){println!("{}",env!("SDK_VALUE"));}\n')
        (work / "probe.c").write_text('#include <sdk.h>\n_Static_assert(ABI == EXPECT, "stale ABI");\n'
                                      'const int tick = TICK;\n')
        (work / "build.rs").write_text(r'''
use std::{env, process::Command};
fn main() {
    for key in ["SDK_DIR","ABI"] { println!("cargo:rerun-if-env-changed={key}"); }
    let dir = env::var("SDK_DIR").unwrap();
    println!("cargo:rerun-if-changed={dir}/sdk.h");
    println!("cargo:rerun-if-changed=probe.c");
    println!("cargo:rerun-if-changed=tick.c");
    let expected = env::var("ABI").unwrap();
    let mut cc = Command::new("cc");
    cc.args(["-std=c11","-I",&dir,"-c","probe.c","-o","probe.o"]);
    assert!(cc.arg(format!("-DEXPECT={expected}")).status().unwrap().success());
    let out = Command::new("cc").args(["-I",&dir,"-E","-P","-include","sdk.h","tick.c"]).output().unwrap();
    assert!(out.status.success());
    println!("cargo:rustc-env=SDK_VALUE={}",String::from_utf8(out.stdout).unwrap().trim());
}
''')
        (work / "tick.c").write_text("ABI TICK\n")
        for version in (1, 2):
            (work / str(version)).mkdir()
            (work / str(version) / "sdk.h").write_text(f"#define ABI {version}\n#define TICK {100*version}\n")
        toolchain = subprocess.check_output(["rustup", "show", "active-toolchain"],
                                            cwd=ROOT, text=True, timeout=30).split()[0]
        history = []
        for version, expected in ((1, 1), (2, 2), (1, 2), (1, 1)):
            env = dict(os.environ, RUSTUP_TOOLCHAIN=toolchain, CARGO_TARGET_DIR=str(work / "target"),
                       SDK_DIR=str(version), ABI=str(expected))
            result = subprocess.run(["cargo", "run", "--offline", "--quiet"], cwd=work, env=env,
                                    capture_output=True, text=True, timeout=120)
            if version != expected:
                if not result.returncode or "stale ABI" not in result.stderr:
                    raise ValueError("stale SDK header not rejected by ABI check")
                continue
            if result.returncode or result.stdout.strip().split() != [str(version), str(100*version)]:
                raise ValueError("SDK switch did not produce the expected runtime configuration")
            history.append(hashlib.sha256((work / "probe.o").read_bytes()).digest())
        if history[0] == history[1] or history[0] != history[2]:
            raise ValueError("SDK object failed A/B/A comparison")
        print("SDK A/B/A: ABI mismatch rejected, runtime and original object restored")


def policies(revision="HEAD"):
    if revision != "HEAD" and not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("invalid framework revision")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True,
                                       stderr=subprocess.DEVNULL, timeout=30)

    result = {}
    for entry in git("ls-tree", "-r", "--name-only", revision, "--", "docs/standards").splitlines():
        path = Path(entry)
        if path.parent != Path("docs/standards") or path.suffix != ".md":
            continue
        text = git("show", revision + ":" + entry)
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


def validate_record(record, today=None, rules=None):
    if (not isinstance(record, dict) or set(record) != {"revision", "lock_sha256", "bin", "rules"}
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
    changed = any(old[key] != new[key] for key in ("revision", "lock_sha256"))
    for key, rule in old["rules"].items():
        replacement = new["rules"][key]
        if changed and (key == "DS-02" or replacement["mode"] == "exception"):
            if rule["evidence"] == replacement["evidence"]:
                raise ValueError("refresh upgrade or compatibility evidence")
        if (rule["scope"] != replacement["scope"] or
                (rule["mode"] == "strengthen" and rule["constraint"] != replacement.get("constraint"))):
            if replacement["mode"] != "exception" or rule["evidence"] == replacement["evidence"]:
                raise ValueError("scope or constraint changes require a newly reviewed exception")


def downstream(path, binary, previous=None):
    """Read only the selected local index and adjacent product manifest and lock."""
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
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    record = json.loads(read(path), object_pairs_hook=unique)
    check_index(record, revision, lock, binary, policies(revision), date.today())
    if previous:
        old = json.loads(read(previous), object_pairs_hook=unique)
        validate_record(old, rules=policies(old["revision"]))
        upgrade(old, record)
    print("Downstream declarations match HEAD, bin, rules and product lock (not build evidence)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--index", type=Path)
    parser.add_argument("--bin")
    parser.add_argument("--previous", type=Path)
    args = parser.parse_args()
    if args.index is None and args.bin is None and args.previous is None:
        sdk_switch()
    elif args.index and args.bin:
        try:
            downstream(args.index, args.bin, args.previous)
        except (ValueError, KeyError, AttributeError, TypeError, OSError, RecursionError, subprocess.SubprocessError):
            raise SystemExit("invalid downstream declarations or unreadable product inputs") from None
    else:
        parser.error("provide both --index and --bin")
