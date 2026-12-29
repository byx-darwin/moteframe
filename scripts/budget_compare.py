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

# Public-only SEC1 point for FR8029D size measurement. No signing key is retained.
SIGNED_KEY = bytes.fromhex(
    "040035d7961f090ba82657396f4ab7cb6249ea8af1eb1305d4bce79283be38b5dc"
    "2967fa0b8ea21eae6dd33fdb9d456c800f01cc452e44baed6953add811beba00")
SIGNED_DEVICE = bytes.fromhex("0123456789abcdef")
SIGNED_CLASS = b"FR8029D EVB test"
SIGNED_SEQUENCE = 2


def signed_inputs():
    return dict(public_sha256=sha256(SIGNED_KEY).hexdigest(), device_id=SIGNED_DEVICE.hex(),
                release_class=SIGNED_CLASS.hex(), sequence=SIGNED_SEQUENCE)


# Pin build directories and commands, including environment transitions after
# the capture. The DP matrix is also checked structurally by assurance.py.
LEGACY_SIGNED_STEP = "b73a067e1943f27a987d5b0cb5997d5bca2fd25536aa028c4608422056717e42"
NATIVE_SIGNED_STEP = "8484e6c7b03130bdcd6025d00f60900b3368482775ac7ff92b7be8f3a6a54cde"
BUILD_STEPS = {
    "signed": "5d18bf0c51a47897dc8ac5b5cc35836d17c2cdde5224dd672a5f4292894f9465",
    "summaries": "16c77db2cd6a3450a0c4640a3280e3f11b617e3b4d4bf8e2446b6bca14303d54",
    "psram": "983b499c8a11f4728a37fe05b82614e5a8d26e1d5de1a0c03e57d81d46405d75",
    "digest": "9a91e9ac463c95912bd00c8cf3a33da3980246f56cce4c39a3e7acdde7da55c5",
}


def verify_steps(source, *, allow_legacy=False):
    observed = {}
    for block in re.split(r"(?m)^      - ", source):
        for key in re.findall(r"(?m)^        id: (.+)$", block):
            if key in BUILD_STEPS:
                if key in observed:
                    raise ValueError("repeated build capture")
                observed[key] = sha256(block.rstrip().encode()).hexdigest()
    if allow_legacy and observed == dict(BUILD_STEPS, signed=LEGACY_SIGNED_STEP):
        return False
    if allow_legacy and observed == dict(BUILD_STEPS, signed=NATIVE_SIGNED_STEP):
        return True  # Native V4 before the Linux lock. Never valid for a current workflow.
    if observed != BUILD_STEPS:
        raise ValueError("build environment or command sequence changed")
    return True


def invocation(step):
    root = "" if step == "summaries" else "../../../"
    return f"python3 -B {root}scripts/budget_compare.py capture {step}"


def versions(data):
    if not isinstance(data, dict) or data.keys() != set(TOOLS) or not all(
            isinstance(v, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", v) for v in data.values()):
        raise ValueError("invalid tool versions")


def producer(info, *, signed=False):
    fields = {"host", "tools", "signed_inputs"} if signed else {"host", "tools"}
    if (not isinstance(info, dict) or info.keys() != fields
            or not re.fullmatch(r"[A-Za-z0-9_]+(?:-[A-Za-z0-9_.]+){2,5}", info["host"])):
        raise ValueError("invalid build environment")
    versions(info["tools"])
    if signed:
        values = info["signed_inputs"]
        if (not isinstance(values, dict) or values.keys() != signed_inputs().keys()
                or not re.fullmatch("[0-9a-f]{64}", values["public_sha256"])
                or not re.fullmatch("[0-9a-f]{16}", values["device_id"])
                or not re.fullmatch("[0-9a-f]{32}", values["release_class"])
                or type(values["sequence"]) is not int or not 1 <= values["sequence"] <= 0xffffffff):
            raise ValueError("invalid signed budget inputs")
    return info


def build_context():
    context = [os.environ[k] for k in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")]
    if (not re.fullmatch("[0-9a-f]{40}", context[0])
            or any(not re.fullmatch("[1-9][0-9]*", x) for x in context[1:])):
        raise ValueError("invalid build identity")
    return context


def capture(step):
    from devices.scripts.firmware_budget import toolchain, version
    cwd = Path.cwd()
    expected = {"psram": "fr8029dp", "signed": "fr8029d", "digest": "fr8029d"}
    root = acceptance.ROOT
    if step in expected:
        root = root/"devices/firmware"/(expected[step]+"-bringup")
    if cwd != root:
        raise ValueError("capture from the actual build directory")
    run = build_context()
    if step == "signed":
        from scripts import release_linux
        if (os.environ.get("FR29_OTA_DEVICE_ID") != SIGNED_DEVICE.hex()
                or os.environ.get("FR29_RELEASE_CLASS") != SIGNED_CLASS.hex()):
            raise ValueError("wrong signed budget environment")
        # Probe inside the actual locked image. Each build checks its tools again.
        tools = release_linux.probe(Path(os.environ["RUNNER_TEMP"])/"fr29-linux")
        if tools != release_linux.LOCK["tools"]:
            raise ValueError("unrecognized Linux toolchain")
        info = dict(host=release_linux.LOCK["host"], tools=tools, signed_inputs=signed_inputs())
    else:
        host, = re.findall(r"^host: (.+)$", version("rustc", "-Vv", cwd=cwd), re.M)
        info = dict(host=host, tools=toolchain(cwd=cwd))
    producer(info, signed=step == "signed")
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
    """Accept the private five-group ledger or complete v2/v3/v4 report exports."""
    keys = acceptance.MATRIX.keys()
    if not isinstance(data, dict):
        raise ValueError("expected an ELF ledger")
    if data.keys() == keys:
        groups, tools, builds = data, {}, {}
    else:
        schema = data["schema"]
        fields = {"schema", "run", "attempt", "revision", "tools", "tool_differences", "groups"}
        if schema in (3, 4):
            fields.add("producers")
        if (type(schema) is not int or schema not in (2, 3, 4) or data.keys() != fields
                or not re.fullmatch("[0-9a-f]{40}", data["revision"])
                or any(type(data[k]) is not int or data[k] < 1 for k in ("run", "attempt"))):
            raise ValueError("invalid archive identity")
        groups, tools, builds = data["groups"], data["tools"], data.get("producers", {})
        if tools.keys() != keys or schema >= 3 and builds.keys() != keys:
            raise ValueError("missing group environment")
        for entry in tools.values():
            versions(entry)
        for group, entry in builds.items():
            producer(entry, signed=schema == 4 and group == "signed")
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
    same_run = "run" in before and before["run"] == after.get("run")
    same_attempt = same_run and before["attempt"] == after["attempt"]
    if same_run:
        if before["revision"] != after["revision"]:
            raise ValueError("conflicting revisions for one workflow run")
        if same_attempt and left != right:
            raise ValueError("conflicting images for one workflow attempt")
    reasons = []
    if not old_builds or not builds:
        reasons.append("unknown producer")
    else:
        old_inputs = old_builds["signed"].get("signed_inputs")
        inputs = builds["signed"].get("signed_inputs")
        if not old_inputs or not inputs:
            reasons.append("unknown signed inputs")
        elif old_inputs != inputs:
            if same_attempt:
                raise ValueError("conflicting signed inputs for one workflow attempt")
            reasons.append("different signed inputs")
        if any((old_builds[k]["host"], old_builds[k]["tools"]) != (v["host"], v["tools"])
               for k, v in builds.items()):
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
