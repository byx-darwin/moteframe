"""Independent reference coverage and opt-in downstream byte budgets."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from .contract_review import label, unique
else:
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
                         ((), ("resources",), ("logging",), ("diagnostics",), ("resources", "logging", "diagnostics"))),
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
        sys.path.insert(0, str(ROOT))
        from devices.scripts import firmware_budget
        print(firmware_budget.summary(rows, firmware_budget.BASE, data["tools"]))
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
