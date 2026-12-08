"""Plan FR8029DP stack readbacks or check dumps from one halted board run."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import struct
import subprocess
import sys


SRAM_START, SRAM_END = 0x20002000, 0x20018000
VTOR = 0xE000ED08
BLE_MINIMUM = 512
REQUIRED = {
    "__sdata", "__edata", "__sbss", "__ebss",
    "__stack_bottom", "__stack_top", "__vectors", "fr29dp_phase",
}
TASKS = {"fr29dp_heartbeat_task", "heartbeat_stack", "idle_stack"}


def parse_layout(nm_output):
    symbols = {}
    for line in nm_output.splitlines():
        name, _, fields = line.partition(" ")
        if name not in REQUIRED and name not in TASKS:
            continue
        parts = fields.split()
        if len(parts) not in (2, 3) or name in symbols:
            raise ValueError(f"invalid or duplicate ELF symbol {name}")
        # POSIX nm can omit the size of a linker label. Objects with a
        # required size are checked below before any readback is planned.
        address = int(parts[1], 16)
        size = int(parts[2], 16) if len(parts) == 3 else 0
        symbols[name] = (address, size)
    missing = REQUIRED - symbols.keys()
    if missing:
        raise ValueError(f"missing FR8029DP ELF symbols: {', '.join(sorted(missing))}")
    task_symbols = TASKS & symbols.keys()
    if task_symbols and task_symbols != TASKS:
        raise ValueError("incomplete FreeRTOS stack symbols")

    data, data_end, bss, bss_end, msp, top, vectors = (
        symbols[name][0] for name in
        ("__sdata", "__edata", "__sbss", "__ebss", "__stack_bottom", "__stack_top", "__vectors")
    )
    if not SRAM_START <= data <= data_end <= bss <= bss_end <= msp < top <= SRAM_END or (msp | top) & 3:
        raise ValueError("invalid FR8029DP static SRAM or MSP range")
    if (vectors % 512 or not (
        0x10000000 <= vectors < 0x10100000 or SRAM_START <= vectors < data
    )):
        raise ValueError("invalid FR8029DP vector table address")
    phase, size = symbols["fr29dp_phase"]
    if size != 4 or phase & 3 or not data <= phase < phase + size <= data_end:
        raise ValueError("invalid FR8029DP phase location")

    captures = {"phase": (phase, size), "vtor": (VTOR, 4), "msp": (msp, top - msp)}
    if task_symbols:
        for name, symbol in (("ble", "heartbeat_stack"), ("idle", "idle_stack")):
            start, size = symbols[symbol]
            if (start | size) & 3 or not bss <= start < start + size <= bss_end:
                raise ValueError(f"invalid {name} task stack range")
            captures[name] = (start, size)
        (first, size), (second, _) = sorted((captures["ble"], captures["idle"]))
        if first + size > second:
            raise ValueError("FreeRTOS task stacks overlap")
    return {"runtime": "freertos" if task_symbols else "bare", "vectors": vectors, "captures": captures}


def read_dump(path, size):
    with path.open("rb") as source:
        data = source.read(size + 1)
    if len(data) != size:
        raise ValueError(f"{path.name}: expected exactly {size} bytes")
    return data


def stack_minimums(layout, overrides=None):
    captures = layout["captures"]
    minimums = {name: BLE_MINIMUM if name == "ble" else 4
                for name in ("msp", "ble", "idle") if name in captures}
    for name, value in (overrides or {}).items():
        if name not in minimums:
            raise ValueError(f"{name} stack is not present in this ELF")
        if type(value) is not int or value % 4:
            raise ValueError(f"{name} stack minimum must be a multiple of 4 bytes")
        floor = minimums[name]
        if value < floor:
            raise ValueError(f"{name} stack minimum must be at least {floor} bytes")
        reserved = captures[name][1]
        if value >= reserved:
            raise ValueError(f"{name} stack minimum must be below its {reserved}-byte reservation")
        minimums[name] = value
    return minimums


def inspect_capture(layout, directory, overrides=None):
    captures = layout["captures"]
    minimums = stack_minimums(layout, overrides)
    raw = {name: read_dump(directory / f"{name}.bin", size)
           for name, (_, size) in captures.items()}
    (phase,) = struct.unpack("<I", raw.pop("phase"))
    (vtor,) = struct.unpack("<I", raw.pop("vtor"))
    if vtor != layout["vectors"]:
        raise ValueError(f"VTOR {vtor:#010x} differs from the ELF vector address {layout['vectors']:#010x}")
    expected = 3 if layout["runtime"] == "freertos" else 1
    if phase != expected:
        raise ValueError(f"firmware phase {phase:#x}; expected {expected:#x}")

    free_by_stack = {}
    for name, dump in raw.items():
        touched = len(dump.lstrip(b"\xa5"))
        if touched == 0:
            raise ValueError(f"{name} stack fill unchanged across the complete dump")
        free = (len(dump) - touched) & ~3
        minimum = minimums[name]
        if free < minimum:
            raise ValueError(f"{name} stack has {free} free bytes; requires at least {minimum}")
        free_by_stack[name] = free
    return {
        "phase": phase,
        "reserved_bytes": {name: len(dump) for name, dump in raw.items()},
        "free_bytes": free_by_stack,
        "ble_minimum_bytes": minimums.get("ble"),
        "minimum_free_bytes": minimums,
        "stack_dump_sha256": {name: sha256(dump).hexdigest() for name, dump in raw.items()},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path, help="unstripped running application ELF")
    parser.add_argument("--nm", default="llvm-nm", help="path to llvm-nm")
    parser.add_argument("--capture-dir", type=Path, help="verify readbacks instead of listing commands")
    parser.add_argument("--min-msp-bytes", type=int, help="minimum free bytes on the main stack")
    parser.add_argument("--min-ble-bytes", type=int, help="minimum free BLE task stack bytes (at least 512)")
    parser.add_argument("--min-idle-bytes", type=int, help="minimum free Idle task stack bytes")
    args = parser.parse_args()
    overrides = {name: value for name, value in (
        ("msp", args.min_msp_bytes), ("ble", args.min_ble_bytes), ("idle", args.min_idle_bytes),
    ) if value is not None}
    try:
        blob = args.elf.read_bytes()
        if (len(blob) < 52 or blob[:7] != b"\x7fELF\x01\x01\x01"
                or struct.unpack_from("<HH", blob, 16) != (2, 40)):
            raise ValueError("expected a linked little-endian ARM ELF32 executable")
        nm = subprocess.run(
            [args.nm, "--format=posix", "--print-size", "--defined-only", "--", str(args.elf)],
            check=True, capture_output=True, text=True,
        )
        layout = parse_layout(nm.stdout)
        report = {
            "elf_sha256": sha256(blob).hexdigest(), "runtime": layout["runtime"],
            "vectors": f"{layout['vectors']:#010x}",
        }
        if args.capture_dir is None:
            report["minimum_free_bytes"] = stack_minimums(layout, overrides)
            report["jlink_commands"] = [
                f"savebin {name}.bin, {address:#010x}, {size:#x}"
                for name, (address, size) in layout["captures"].items()
            ]
        else:
            report.update(inspect_capture(layout, args.capture_dir, overrides))
        print(json.dumps(report, indent=2))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"FR8029DP stack check failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
