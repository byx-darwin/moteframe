"""Compare complete, checked ELF ledgers. Record build tools before starting each CI build."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from . import acceptance
else:
    import acceptance


PREFIX = "MoteFrame producer v1 "
STEPS = {"signed": "signed", "dp": "psram", "digest": "digest", "mh": "summaries", "services": "summaries"}
TOOLS = ("rustc", "cargo", "clang", "rust-lld")


# Pin build directories and commands, including environment transitions after
# the capture. The DP matrix is also checked structurally by assurance.py.
BUILD_STEPS = {
    "signed": "b73a067e1943f27a987d5b0cb5997d5bca2fd25536aa028c4608422056717e42",
    "summaries": "16c77db2cd6a3450a0c4640a3280e3f11b617e3b4d4bf8e2446b6bca14303d54",
    "psram": "983b499c8a11f4728a37fe05b82614e5a8d26e1d5de1a0c03e57d81d46405d75",
    "digest": "9a91e9ac463c95912bd00c8cf3a33da3980246f56cce4c39a3e7acdde7da55c5",
}


def verify_steps(source):
    observed = {}
    for block in re.split(r"(?m)^      - ", source):
        for key in re.findall(r"(?m)^        id: (.+)$", block):
            if key in BUILD_STEPS:
                if key in observed:
                    raise ValueError("repeated build capture")
                observed[key] = sha256(block.rstrip().encode()).hexdigest()
    if observed != BUILD_STEPS:
        raise ValueError("build environment or command sequence changed")


def invocation(step):
    root = "" if step == "summaries" else "../../../"
    return f"python3 -B {root}scripts/budget_compare.py capture {step}"


def versions(data):
    if not isinstance(data, dict) or data.keys() != set(TOOLS) or not all(
            isinstance(v, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", v) for v in data.values()):
        raise ValueError("invalid tool versions")


def producer(info):
    if (not isinstance(info, dict) or info.keys() != {"host", "tools"}
            or not re.fullmatch(r"[A-Za-z0-9_]+(?:-[A-Za-z0-9_.]+){2,5}", info["host"])):
        raise ValueError("invalid build environment")
    versions(info["tools"])
    return info


def capture(step):
    from devices.scripts.firmware_budget import toolchain, version
    cwd = Path.cwd()
    expected = {"psram": "fr8029dp", "signed": "fr8029d", "digest": "fr8029d"}
    root = acceptance.ROOT
    if step in expected:
        root = root/"devices/firmware"/(expected[step]+"-bringup")
    if cwd != root:
        raise ValueError("capture from the actual build directory")
    host, = re.findall(r"^host: (.+)$", version("rustc", "-Vv", cwd=cwd), re.M)
    run = [os.environ[k] for k in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")]
    if not re.fullmatch("[0-9a-f]{40}", run[0]) or any(not re.fullmatch("[1-9][0-9]*", x) for x in run[1:]):
        raise ValueError("invalid build identity")
    info = producer(dict(host=host, tools=toolchain(cwd=cwd)))
    print(PREFIX+json.dumps(dict(context=run, step=step, producer=info), sort_keys=True), flush=True)


def differences(tools):
    result = {}
    for name in TOOLS:
        by_version = {}
        for group in sorted(tools):
            by_version.setdefault(tools[group][name], []).append(group)
        if len(by_version) > 1:
            result[name] = by_version
    return result


def ledger(data, identities):
    """Accept the private five-group ledger or complete v2/v3 report exports."""
    keys = acceptance.MATRIX.keys()
    if not isinstance(data, dict):
        raise ValueError("expected an ELF ledger")
    if data.keys() == keys:
        groups, tools, builds = data, {}, {}
    else:
        schema = data["schema"]
        fields = {"schema", "run", "attempt", "revision", "tools", "tool_differences", "groups"}
        if schema == 3:
            fields.add("producers")
        if (type(schema) is not int or schema not in (2, 3) or data.keys() != fields
                or not re.fullmatch("[0-9a-f]{40}", data["revision"])
                or any(type(data[k]) is not int or data[k] < 1 for k in ("run", "attempt"))):
            raise ValueError("invalid archive identity")
        groups, tools, builds = data["groups"], data["tools"], data.get("producers", {})
        if tools.keys() != keys or schema == 3 and builds.keys() != keys:
            raise ValueError("missing group environment")
        for entry in tools.values():
            versions(entry)
        for entry in builds.values():
            producer(entry)
        if (differences(tools) != data["tool_differences"] or tools["mh"] != tools["services"]
                or builds.get("mh") != builds.get("services")):
            raise ValueError("inconsistent environment ledger")
    if groups.keys() != keys:
        raise ValueError("incomplete archive")
    images = {}
    for group, rows in groups.items():
        acceptance.check_rows(group, rows, identities=identities)
        for row in rows:
            profile = row["profile"]
            key = (group, row["chip"], row["target"], row["storage"], row["runtime"],
                   tuple(profile) if group == "services" else profile, row["slot"])
            images[key] = row
    return images, tools, builds


def compare(before, after):
    identities = {}
    left, old_tools, old_builds = ledger(before, identities)
    right, tools, builds = ledger(after, identities)
    # A rerun gets a new attempt. Two exports of one attempt must agree
    # for every configuration even if their row order differs.
    if "run" in before and before["run"] == after.get("run"):
        if before["revision"] != after["revision"]:
            raise ValueError("conflicting revisions for one workflow run")
        if before["attempt"] == after["attempt"] and left != right:
            raise ValueError("conflicting images for one workflow attempt")
    reasons = []
    if not old_builds or not builds:
        reasons.append("unknown producer")
    elif old_builds != builds:
        reasons.append("different producers")
    if not tools or not old_tools:
        reasons.append("unknown checker")
    elif old_tools != tools:
        reasons.append("different checkers")
    for checks, producers in ((old_tools, old_builds), (tools, builds)):
        if any(p["tools"] != checks[g] for g, p in producers.items()):
            reasons.append("producer/checker tool mismatch")
            break
    deltas = []
    for key, image in sorted(left.items()):
        candidate = right[key]
        if image["elf_sha256"] != candidate["elf_sha256"]:
            delta = {m: candidate["bytes"][m]-image["bytes"][m] for m in acceptance.BUDGET_METRICS}
            deltas.append(dict(key=key, before=image["elf_sha256"], after=candidate["elf_sha256"], bytes=delta))
    return dict(count=len(left), changed=len(deltas), comparable=not reasons, reasons=reasons,
                revision=[before.get("revision"), after.get("revision")], deltas=deltas)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("capture").add_argument("step", choices=sorted(set(STEPS.values())))
    diff = commands.add_parser("compare")
    diff.add_argument("before", type=Path)
    diff.add_argument("after", type=Path)
    diff.add_argument("--require-comparable", action="store_true")
    args = parser.parse_args()
    if args.action == "capture":
        capture(args.step)
        return 0
    result = compare(acceptance.load(args.before), acceptance.load(args.after))
    print(json.dumps(result, sort_keys=True, indent=2))
    return 2 if args.require_comparable and not result["comparable"] else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (AttributeError, KeyError, TypeError, ValueError, OSError, RecursionError, subprocess.SubprocessError):
        sys.exit("Budget or build evidence invalid. Verify the complete group and environment inventories.")
