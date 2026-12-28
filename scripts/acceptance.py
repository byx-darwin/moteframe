"""Independent reference coverage and opt-in downstream byte budgets."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from .contract_review import label, unique
else:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from contract_review import label, unique

ROOT = Path(__file__).resolve().parents[1]


def required(chips, variants):
    return frozenset((chip, runtime, variant) for chip in chips
                     for runtime in ("bare", "freertos") for variant in variants)


def wireless(chip, variants):
    return frozenset((*key, slot) for key in required((chip,), variants) for slot in ("a", "b"))


# Deliberately separate from the tables that drive the builds.
MATRIX = {
    "services": required(("fr8026d", "fr8029d", "fr8029dp", "mh1902t"),
                         ((), ("resources",), ("logging",), ("diagnostics",),
                          ("resources", "logging"), ("resources", "diagnostics"), ("logging", "diagnostics"),
                          ("resources", "logging", "diagnostics"))),
    "digest": wireless("fr8029d", ("ota", "ota-dle", "peripheral", "dual")),
    "signed": wireless("fr8029d", ("signed-peripheral", "signed-dual")),
    "dp": wireless("fr8029dp", ("peripheral", "dual")),
    "mh": required(("mh1902t",), ("off", "i2c", "spi", "pwm", "adc", "watchdog", "all")),
}


def verify_group(group, rows):
    expected = MATRIX[group]
    if len(rows) != len(expected) or set(rows) != expected:
        raise ValueError(f"{group}: missing, unexpected or duplicate matrix entry")


def verify_services(rows):
    for row in rows:
        if not isinstance(row["services"], list) or not all(isinstance(s, str) for s in row["services"]):
            raise ValueError("invalid service matrix")
    verify_group("services", [(r["chip"], r["runtime"], tuple(r["services"])) for r in rows])


BUDGET_PREFIX = "MoteFrame ELF v2 "
BUDGET_METRICS = ("load", "static", "msp", "task_stacks", "reserved_diagnostics", "free", "largest_gap")


def budget_row(group, identity, sizes, sha):
    chip, runtime, profile, *slots = identity
    load, static, msp, tasks, diagnostics, ram = sizes
    if group == "services":
        profile = list(profile)
    return dict(group=group, chip=chip, runtime=runtime, profile=profile, slot=slots[0] if slots else None,
                storage="SRAM" if group == "services" and chip in ("fr8026d", "fr8029dp") else "Flash",
                target="thumbv7m-none-eabi" if chip == "mh1902t" else "thumbv8m.main-none-eabi",
                ram_offsets=ram["offsets"],
                bytes=dict(load=load, static=static, msp=msp, task_stacks=tasks, reserved_diagnostics=diagnostics,
                           free=ram["free"], largest_gap=ram["largest_gap"]), elf_sha256=sha)


# Rust 1.100.1, slot A, bare then FreeRTOS. Flash, static span (including gaps).
D = {
    "ota": ((81840, 2048), (84872, 2392)),
    "ota-dle": ((87588, 2560), (90636, 2904)),
    "peripheral": ((80824, 2048), (83856, 2392)),
    "dual": ((117776, 2052), (120808, 2396)),
    "signed-peripheral": ((123424, 2560), (126456, 2904)),
    "signed-dual": ((158168, 2564), (161192, 2908)),
}
DP = {"peripheral": ((116388, 1196), (119572, 35292)),
      "dual": ((150532, 1360), (153676, 35452))}
# Independent slot B reference spans. Equal entries were measured in both slots.
D_B = {
    "ota": ((81832, 2048), (84872, 2392)),
    "ota-dle": ((87588, 2560), (90660, 2904)),
    "peripheral": ((80824, 2048), (83856, 2392)),
    "dual": ((117776, 2052), (120808, 2396)),
    "signed-peripheral": ((123376, 2560), (126408, 2904)),
    "signed-dual": ((158248, 2564), (161304, 2908)),
}
DP_B = {"peripheral": ((116388, 1196), (119572, 35292)),
        "dual": ((150532, 1360), (153676, 35452))}
MH = {"off": (1508, 4476), "i2c": (4344, 7308), "spi": (4124, 7080), "pwm": (2836, 5800),
      "adc": (3352, 6280), "watchdog": (2624, 5580), "all": (5424, 8388)}


def check_profile(group, key, pair):
    """Use the same slot and runtime limits before publication and after export."""
    from devices.scripts.firmware_budget import check_budget
    _, runtime, profile, *slots = key
    rtos = int(runtime == "freertos")
    if group == "mh":
        reference = MH[profile][rtos], (2384 if rtos else 32) + 8 * (profile == "all")
        check_budget(pair, reference, (9216, 2560), (256, 64))
    else:
        a, b = (DP, DP_B) if group == "dp" else (D, D_B)
        reference = (a if slots == ["a"] else b)[profile][rtos]
        check_budget(pair, reference, (216 * 1024, 40960 if group == "dp" else 4096), (1024, 128))


def check_layout(group, key, metrics, offsets):
    # Recheck the ledger after export, independent of the Markdown rendering.
    from devices.scripts.firmware_budget import WINDOWS, region
    chip, runtime, profile = key[:3]
    low, high, limit = WINDOWS[chip]
    if group == "dp":
        low, high = 0x20002000, 0x2000d800
    if len(key) == 4:
        limit = 216 * 1024
    elif group == "mh":
        limit = 9216
    d, rtos = chip == "fr8029d", runtime == "freertos"
    if d:
        extra = 8192 * ("dual" in profile) + 16384 * (group == "signed")
        msp = 1792 if rtos else 22272 + extra
        tasks = 17408 if group == "services" else 22528 + extra
    elif group == "dp":
        msp, tasks = (4096 if rtos else 38912), 33792
    else:
        msp = tasks = 2048
    used = metrics["static"] + metrics["msp"] + metrics["reserved_diagnostics"]
    # FR8029D reserves task stacks separately. The other chips include them in BSS.
    if d:
        used += metrics["task_stacks"]
    if (metrics["load"] > limit or metrics["msp"] != msp
            or metrics["reserved_diagnostics"] != (256 if d else 0)
            or metrics["task_stacks"] != (tasks if rtos else 0)
            or not d and metrics["task_stacks"] > metrics["static"]
            or used + metrics["free"] != high - low):
        raise ValueError("inconsistent reference memory layout")

    # Offsets are relative to this profile's runtime bank. Only top-level
    # intervals belong here. Nested task stacks already occupy static RAM.
    names = ["static", "msp"]
    if d:
        names.append("reserved_diagnostics")
        if rtos:
            names.append("task_stacks")
    byte_fields(offsets, set(names))
    # Offsets are fixed by the reference link scripts. A coherent relocation
    # is still a different layout and requires explicit review.
    if d:
        if group == "services":
            start = 1024 if rtos else 4096
        elif group == "signed" or profile == "ota-dle":
            start = 4096 if rtos else 5632
        else:
            start = 2560 if rtos else 4096
        if rtos and offsets["task_stacks"] != start:
            raise ValueError("wrong task stack anchor")
        bottom = start + (tasks if rtos else 0)
        if offsets["reserved_diagnostics"] != bottom + msp:
            raise ValueError("wrong diagnostic anchor")
    elif group == "dp":
        bottom = 40960 if rtos else 8192
    else:
        bottom = 63488 if chip == "mh1902t" else 10240
    if offsets["static"] != 0 or offsets["msp"] != bottom:
        raise ValueError("wrong static or MSP anchor")
    actual = region(low, high, [(low + offsets[name], metrics[name]) for name in names])
    if any(metrics[field] != size for field, size in actual.items()):
        raise ValueError("free intervals differ from ELF layout")


def check_rows(group, rows, *, identities=None):
    # Share this ledger across one export only. Feature labels may differ
    # when the linker eliminates a feature, but the image cannot change.
    if identities is None:
        identities = {}
    keys = []
    for row in rows:
        profile = row["profile"]
        if group == "services":
            if not isinstance(profile, (tuple, list)):
                raise ValueError("invalid service profile")
            profile = tuple(profile)
        key = (row["chip"], row["runtime"], profile)
        if row["slot"] is not None:
            key += (row["slot"],)
        keys.append(key)
        metrics = row["bytes"]
        byte_fields(metrics, set(BUDGET_METRICS))
        offsets = row.get("ram_offsets")
        if not isinstance(offsets, dict):
            raise ValueError("missing RAM layout")
        sizes = (*[metrics[k] for k in BUDGET_METRICS[:5]], dict(metrics, offsets=offsets))
        if (not re.fullmatch("[0-9a-f]{64}", row["elf_sha256"]) or not metrics["load"]
                or not metrics["msp"] or metrics["largest_gap"] > metrics["free"]
                or bool(metrics["largest_gap"]) != bool(metrics["free"])
                or row != budget_row(group, key, sizes, row["elf_sha256"])):
            raise ValueError("invalid budget record")
        # Service profiles require distinct BOARD/BOOT symbols even when
        # the size happens to coincide. Other flags may link identically.
        service = profile if group == "services" else ()
        identity = (row["chip"], row["target"], row["runtime"], row["storage"], row["slot"], offsets, service,
                    *(metrics[k] for k in BUDGET_METRICS))
        if identities.setdefault(row["elf_sha256"], identity) != identity:
            raise ValueError("one ELF digest has conflicting identities or sizes")
    verify_group(group, keys)
    images = dict(zip(keys, rows))
    for key, row in images.items():
        pair = row["bytes"]["load"], row["bytes"]["static"]
        if group == "services":
            from devices.scripts.firmware_budget import check_service
            off = images[key[:2]+((),)]["bytes"]
            check_service(key[0], key[1] == "freertos", key[2], pair, (off["load"], off["static"]))
        else:
            check_profile(group, key, pair)
        check_layout(group, key, row["bytes"], row["ram_offsets"])
        if len(key) == 4 and key[3] == "b" and images[(*key[:3], "a")]["elf_sha256"] == row["elf_sha256"]:
            raise ValueError("distinct slot images required")


def emit_budgets(group, rows, tools):
    """Keep Markdown on stdout. Export only the reviewed measurements, never paths or raw images."""
    check_rows(group, rows)
    context = None
    if os.environ.get("GITHUB_ACTIONS") == "true":
        context = [os.environ[name] for name in ("GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")]
        if (not re.fullmatch("[0-9a-f]{40}", context[0])
                or any(not re.fullmatch("[1-9][0-9]*", n) for n in context[1:])):
            raise ValueError("bad budget context")
    for row in rows:
        print(BUDGET_PREFIX + json.dumps(dict(context=context, tools=tools, image=row),
                                        sort_keys=True, separators=(",", ":")), file=sys.stderr)


def services(summary):
    # Check the actual JSON output even in Markdown mode. Build only once.
    script = ROOT / "devices/scripts/firmware_budget.py"
    raw = subprocess.check_output([sys.executable, "-B", str(script)], cwd=ROOT)
    data = json.loads(raw)
    rows = data["images"]
    verify_services(rows)
    if __package__:
        from .assurance import receipt
    else:
        from assurance import receipt
    if summary:
        from devices.scripts import firmware_budget
        print(firmware_budget.summary(rows, firmware_budget.BASE, data["tools"]))
        emit_budgets("services", [
            budget_row("services", (row["chip"], row["runtime"], row["services"]),
                       tuple(row[k] for k in (*BUDGET_METRICS[:5], "ram")), row["sha256"])
            for row in rows], data["tools"])
    else:
        sys.stdout.buffer.write(raw)
    receipt("services")


METRICS = {"flash", "static_ram", "msp", "tasks"}


def byte_fields(row, fields):
    if not isinstance(row, dict) or row.keys() != fields or any(
            type(n) is not int or n < 0 or n > 0xffff_ffff for n in row.values()):
        raise ValueError("expected unsigned byte counts")


def product(policy, measurements):
    """Compare explicit private profiles, without assuming a particular memory layout."""
    if (not isinstance(policy, dict) or not policy or not isinstance(measurements, dict)
            or policy.keys() != measurements.keys()):
        raise ValueError("product profile mismatch")
    for key, rule in policy.items():
        label(key)
        if not isinstance(rule, dict) or rule.keys() != {"limit", "baseline", "growth", "minimum"}:
            raise ValueError("invalid product limits")
        for field in ("limit", "baseline", "growth"):
            byte_fields(rule[field], METRICS)
        byte_fields(rule["minimum"], {"msp", "tasks"})
        row = measurements[key]
        if (not isinstance(row, dict) or not isinstance(row.get("elf_sha256"), str)
                or not re.fullmatch("[a-f0-9]{64}", row["elf_sha256"])):
            raise ValueError("missing ELF digest")
        byte_fields({k: v for k, v in row.items() if k != "elf_sha256"}, METRICS)
        for name in METRICS:
            maximum = min(rule["limit"][name], rule["baseline"][name] + rule["growth"][name])
            if not rule["minimum"].get(name, 0) <= row[name] <= maximum:
                raise ValueError(f"{name} outside reviewed budget")


def load(path, *, expected_sha256=None):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 1048576:
        raise ValueError("expected bounded regular input")
    blob = path.read_bytes()
    if expected_sha256 is not None and hashlib.sha256(blob).hexdigest() != expected_sha256:
        raise ValueError("budget digest differs from reviewed index")
    return json.loads(blob, object_pairs_hook=unique)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    modes.add_parser("services").add_argument("--summary", action="store_true")
    check = modes.add_parser("product")
    check.add_argument("policy", type=Path)
    check.add_argument("measurements", type=Path)
    args = parser.parse_args()
    if args.mode == "services":
        return services(args.summary)
    try:
        product(load(args.policy), load(args.measurements))
    except (ValueError, OSError, RecursionError, TypeError):
        raise SystemExit("invalid product inputs or budget violation") from None
    print("Product declarations within budget (ELF provenance and measured stack usage not verified)")


if __name__ == "__main__":
    main()
