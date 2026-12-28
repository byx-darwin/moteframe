"""Offline, opt-in ELF comparisons. Run with the CI model Python (pyelftools 0.32)."""
import argparse
import hashlib
import io
from itertools import combinations
import json
import os
import re
from pathlib import Path
import struct
import sys
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
if __name__ == "__main__":
    sys.path.insert(0, str(ROOT))
from scripts.arm_image import check_elf

FEATURES = ("resources", "logging", "diagnostics")
PROFILES = tuple(item for n in range(len(FEATURES)+1) for item in combinations(FEATURES, n))
# Reviewed 100ac12 release PT_LOAD spans and .data..end-of-BSS, bare then RTOS.
# Task stacks are part of BSS except for FR8029D's separate .freertos_stacks.
BASE = {
    "fr8026d": ((644, 12), (3788, 2364)),
    "fr8029dp": ((788, 16), (4036, 2372)),
    "fr8029d": ((68024, 604), (71296, 948)),
    "mh1902t": ((1508, 32), (4476, 2384)),
}
ORIGIN = {"fr8026d": 0x20002000, "fr8029dp": 0x20002000,
          "fr8029d": 0x10002000, "mh1902t": 0x01001000}


# Reviewed reference layouts only. XIP and SRAM images may have separate
# load and runtime addresses. No physical aliases in these linker profiles.
WINDOWS = {
    "mh1902t": (0x20000000, 0x20010000, 32*1024),
    "fr8026d": (0x20005000, 0x20008000, 12*1024),
    "fr8029dp": (0x20005000, 0x20008000, 12*1024),
    "fr8029d": (0x20003000, 0x20018000, 232*1024),
}


def disjoint(spans, aliases=()):
    """Normalize complete alias windows and reject wrapped or intersecting byte ranges."""
    for first, end, physical in aliases:
        if not (0 <= first < end <= 1 << 32 and 0 <= physical <= (1 << 32)-(end-first)):
            raise ValueError("invalid alias mapping")
    if aliases:
        disjoint([(a, b-a) for a, b, _ in aliases])
    areas = []
    for start, size in spans:
        if start < 0 or size < 0 or start + size > 1 << 32:
            raise ValueError("address outside ARM32")
        if not size:
            continue
        for first, end, physical in aliases:
            if start < end and first < start + size:
                if not first <= start <= start + size <= end:
                    raise ValueError("partial alias")
                start += physical - first
                if start < 0 or start + size > 1 << 32:
                    raise ValueError("invalid alias")
                break
        areas.append((start, start + size))
    cursor = 0
    areas.sort()
    for start, end in areas:
        if start < cursor:
            raise ValueError("overlapping physical regions")
        cursor = end
    return areas


def region(low, high, spans, aliases=()):
    """Free intervals in one reviewed physical bank. Parent ranges only."""
    if not 0 <= low < high <= 1 << 32:
        raise ValueError("invalid physical bank")
    cursor, free, largest = low, 0, 0
    for begin, end in disjoint(spans, aliases) + [(high, high)]:
        if begin < cursor or end > high:
            raise ValueError("outside physical bank")
        free += begin - cursor
        largest = max(largest, begin - cursor)
        cursor = end
    return dict(free=free, largest_gap=largest)


def coverage(segment, members):
    """Allow internal linker alignment, never anonymous leading or trailing bytes."""
    start, memory, stored = segment
    backed = [a+n for a, n, initialized in members if initialized]
    if (not members or min(a for a, _, _ in members) != start
            or max(a+n for a, n, _ in members) != start+memory
            or max(backed, default=start) != start+stored):
        raise ValueError("unexplained load segment extent")


def layout(elf, chip, origin, symbols, tasks):
    """Check load segments, run sections, then nested stacks as separate ledgers."""
    low, high, size = WINDOWS[chip]
    if origin != ORIGIN[chip]:
        if (chip, origin) not in {("fr8029d", 0x10006000), ("fr8029d", 0x10042000),
                                 ("fr8029dp", 0x10080000), ("fr8029dp", 0x10042000)}:
            raise ValueError("unreviewed image origin")
        size = 216 * 1024
        if chip == "fr8029dp":
            low, high = 0x20002000, 0x2000d800
    return mapped_region(elf, origin, origin+size, low, high, symbols, tasks)


def mapped_region(elf, origin, image_end, low, high, symbols, tasks):
    """Validate file and memory mappings independently of the board profile."""
    load, run, mappings = [], [], []
    for seg in elf.iter_segments():
        if seg["p_type"] != "PT_LOAD":
            continue
        addr, count = seg["p_paddr"], seg["p_filesz"]
        dst, length = seg["p_vaddr"], seg["p_memsz"]
        if count:
            if not origin <= addr < addr + count <= image_end or len(seg.data()) != count:
                raise ValueError("outside image or truncated load")
            load.append((addr, count))
        if length:
            if not (low <= dst < dst+length <= high or
                    (addr == dst and origin <= dst < dst+length <= image_end)):
                raise ValueError("unexpected run address")
            run.append((dst, length))
            mappings.append((dst, length, count, seg["p_offset"]))
        if count > length:
            raise ValueError("load exceeds run segment")
    disjoint(load)
    disjoint(run)
    bottom, top = (symbols[k]["st_value"] for k in ("__stack_bottom", "__stack_top"))
    if not low <= bottom < top <= high:
        raise ValueError("invalid MSP window")
    offsets = {"msp": bottom - low}
    reserved = [(bottom, top-bottom)]
    sections = list(reserved)
    members = {addr: [] for addr, *_ in mappings}
    static = {}
    names = set()
    for sec in elf.iter_sections():
        if not sec["sh_flags"] & 2:
            if sec.name in {".data", ".bss", ".freertos_stacks", ".diagnostics"}:
                raise ValueError("RAM section missing allocation flag")
            continue
        if sec.name in names:
            raise ValueError("duplicate allocated section")
        names.add(sec.name)
        begin, length = sec["sh_addr"], sec["sh_size"]
        if sec.name in (".data", ".bss"):
            static[sec.name] = (begin, begin+length)
        if sec.name == ".data" and sec["sh_type"] != "SHT_PROGBITS":
            raise ValueError("missing initialized data")
        if not length:
            continue
        if sec.name in {".data", ".bss", ".freertos_stacks", ".diagnostics"}:
            if not low <= begin < begin + length <= high:
                raise ValueError("section outside RAM")
        elif not origin <= begin < begin + length <= image_end:
            raise ValueError("unaccounted runtime section")
        empty = sec["sh_type"] == "SHT_NOBITS"
        if empty != (sec.name in {".bss", ".freertos_stacks", ".diagnostics"}):
            raise ValueError("wrong section initialization")
        if sec.name in {".freertos_stacks", ".diagnostics"}:
            offsets["task_stacks" if sec.name == ".freertos_stacks" else "reserved_diagnostics"] = begin - low
            reserved.append((begin, length))
        else:
            matches = [(begin-addr, count, offset) for addr, mem, count, offset in mappings
                       if addr <= begin and begin + length <= addr + mem]
            if len(matches) != 1:
                raise ValueError("section outside segment")
            displacement, count, offset = matches[0]
            members[begin-displacement].append((begin, length, not empty))
            if empty:
                if displacement < count:
                    raise ValueError("unexpected load into BSS")
            elif displacement + length > count or offset + displacement != sec["sh_offset"]:
                raise ValueError("section not backed by load bytes")
        sections.append((begin, length))
    for addr, mem, count, _ in mappings:
        coverage((addr, mem, count), members[addr])
    disjoint(run + reserved)
    disjoint(sections)
    disjoint([(symbols[k]["st_value"], symbols[k]["st_size"]) for k in tasks])
    if set(static) != {".data", ".bss"}:
        raise ValueError("missing static extent")
    begin, initialized = static[".data"]
    zero, end = static[".bss"]
    if not low <= begin <= initialized <= zero <= end <= bottom:
        raise ValueError("invalid static extent")
    offsets["static"] = begin - low
    return dict(region(low, high, [(begin, end-begin), *reserved]), offsets=offsets)


def check_budget(sample, reference, limits, growth):
    for pair in (sample, reference, limits, growth):
        if len(pair) != 2 or any(type(n) is not int or n < 0 for n in pair):
            raise ValueError("need nonnegative integer byte pairs")
    for index, metric in enumerate(("load", "static RAM")):
        bound = min(limits[index], reference[index] + growth[index])
        if sample[index] > bound:
            raise ValueError(f"{metric}: {sample[index]} B exceeds {bound} B")


def check_ram_sections(sections):
    known = {".data", ".bss", ".diagnostics", ".freertos_stacks"}
    for section in sections:
        h = section.header
        if h["sh_flags"] & 3 == 3 and h["sh_size"] and section.name not in known:
            raise ValueError(f"unbudgeted writable section: {section.name}")


def service_paths(graph, options):
    """Compare the target's resolved normal dependencies with the shipping selection."""
    stack, paths, providers = [], [], set()
    unexpected = set()
    root_services = set()
    wanted = set(options)
    for line in graph.splitlines():
        match = re.fullmatch(r"(\d+)([\w-]+) (v[^|]+)\|([^ ]*)(?: \(\*\))?", line)
        if not match:
            raise ValueError("invalid Cargo tree row")
        depth, name, identity, features = match.groups()
        level = int(depth)
        if level > len(stack) or (level == 0 and stack):
            raise ValueError("invalid dependency depth or multiple roots")
        stack[level:] = [name]
        active = set(features.split(",")) if features else set()
        if level == 0:
            if len(active & {"ble-gatt-peripheral", "ble-gatt-client", "ble-gatt-dual"}) > 1:
                raise ValueError("conflicting GATT profiles")
            root_services = active.intersection(FEATURES)
        if name == "moteframe-services":
            path = " -> ".join(stack)
            if not wanted or active != wanted:
                unexpected.add(tuple(sorted(active)))
            paths.append(path)
            providers.add(identity)
    if unexpected:
        raise ValueError(f"unexpected unified service selection {sorted(unexpected)} via {paths}")
    if not stack or len(providers) != int(bool(wanted)) or root_services != wanted:
        raise ValueError("missing or conflicting service providers or root features")
    return paths


def resolved_services(tree, env, options):
    graph = subprocess.check_output(tree + ["-e", "normal", "--prefix", "depth", "--format", "{p}|{f}"],
                                    cwd=ROOT, env=env, text=True)
    try:
        return service_paths(graph, options)
    except ValueError as exc:
        if "moteframe-services v" not in graph:
            raise
        # Package features are unified. Only the reverse feature tree attributes activation.
        try:
            why = subprocess.check_output(tree + ["-e", "normal,features", "-i", "moteframe-services"],
                                          cwd=ROOT, env=env, text=True, stderr=subprocess.STDOUT)
        except subprocess.CalledProcessError as failure:
            why = failure.output
        raise ValueError(f"{exc}\n{why.replace(str(ROOT), '.')}") from exc


def check_symbols(options, board, boot):
    # Current reference binaries use a single static Map and a shared Monitor.
    expected = 32 * ("logging" in options) + 16 * ("diagnostics" in options)
    if boot != expected or board != (12 if "resources" in options else 0):
        raise ValueError(f"unexpected service symbols: BOARD={board}, BOOT={boot}")


def measure(blob, chip, rtos):
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(blob))
    check_elf(elf, chip)
    check_ram_sections(elf.iter_sections())
    symbols = {s.name: s for s in elf.get_section_by_name(".symtab").iter_symbols()}
    # Rust v0 symbols contain length-prefixed identifiers. Fail closed on drift.
    board = sum(s["st_size"] for n, s in symbols.items() if n.endswith("5BOARD"))
    boot = sum(s["st_size"] for n, s in symbols.items() if n.endswith("18moteframe_services4BOOT"))
    top = symbols["__stack_top"]["st_value"]
    bottom = symbols["__stack_bottom"]["st_value"]
    msp = top - bottom
    if msp != ((1792 if rtos else 22272) if chip == "fr8029d" else 2048):
        raise ValueError("unexpected MSP reservation")
    data = elf.get_section_by_name(".data")
    bss = elf.get_section_by_name(".bss")
    end = bss["sh_addr"] + bss["sh_size"]
    static = end - data["sh_addr"]
    if not (0x20000000 <= data["sh_addr"] <= bss["sh_addr"] <= end <= bottom):
        raise ValueError("unexpected static RAM layout")
    task_section = elf.get_section_by_name(".freertos_stacks")
    separate = task_section["sh_size"] if task_section else 0
    names = {"fr8026d": ("fr26_idle_stack", "fr26_heartbeat_stack"),
             "fr8029d": ("fr29_idle_task_stack", "fr29_ble_task_stack")
             }.get(chip, ("idle_stack", "heartbeat_stack"))
    tasks = [symbols[n]["st_size"] for n in names if n in symbols]
    expected = [1024, 16384 if chip == "fr8029d" else 1024] if rtos else []
    if tasks != expected or separate != (sum(tasks) if chip == "fr8029d" else 0):
        raise ValueError("unexpected task stack layout")
    if separate and not (end <= task_section["sh_addr"] <= bottom - separate):
        raise ValueError("task stacks overlap static RAM or MSP")
    ram = layout(elf, chip, ORIGIN[chip], symbols, names if rtos else ())
    area = task_section if separate else bss
    for name in names if rtos else ():
        offset = symbols[name]["st_value"] - area["sh_addr"]
        if not 0 <= offset <= area["sh_size"] - symbols[name]["st_size"]:
            raise ValueError(f"task stack outside reserved area: {name}")
    diag = elf.get_section_by_name(".diagnostics")
    reserved = diag["sh_size"] if diag else 0
    if reserved != (256 if chip == "fr8029d" else 0):
        raise ValueError("unexpected diagnostic reservation")
    if reserved and diag["sh_addr"] != top:
        raise ValueError("unexpected diagnostic address")
    loads = sorted((s["p_paddr"], s.data()) for s in elf.iter_segments()
                   if s["p_type"] == "PT_LOAD" and s["p_filesz"])
    cursor = ORIGIN[chip]
    digest = hashlib.sha256()
    for address, payload in loads:
        if address != cursor:
            raise ValueError("unexpected load address or hole")
        digest.update(payload)
        cursor += len(payload)
    if not loads or struct.unpack_from("<I", loads[0][1])[0] != top:
        raise ValueError("missing reset vectors or wrong stack pointer")
    return dict(ram=ram, board_bytes=board, boot_bytes=boot, load=cursor - ORIGIN[chip], static=static, msp=msp, task_stacks=sum(tasks),
                separate_stacks=separate, reserved_diagnostics=reserved,
                storage="SRAM" if ORIGIN[chip] >= 0x20000000 else "Flash",
                sha256=hashlib.sha256(blob).hexdigest(), payload_sha256=digest.hexdigest())


def build(chip, rtos, options, directory):
    fw = ROOT / "devices" / "firmware" / (chip + "-bringup")
    target = "thumbv7m-none-eabi" if chip == "mh1902t" else "thumbv8m.main-none-eabi"
    binary = {"fr8026d": "fr8026d-freertos" if rtos else "fr8026d-bare",
              "fr8029dp": "fr8029dp-heartbeat", "fr8029d": "fr8029d-ble-adv",
              "mh1902t": "mh1902t-reference"}[chip]
    features = list(options)
    if rtos:
        features.append("ble-gatt-freertos" if chip == "fr8029d" else "freertos")
    if chip == "mh1902t":
        features.append("sdk-reference")
    if chip == "fr8029d":
        features.extend(("ble-gatt-event-driven", "ble-gatt-xip"))
        cmd = ["sh", str(fw / "build-radio.sh"), "--offline"]
    else:
        cmd = ["cargo", "build", "--frozen", "--release", "--target", target,
               "--manifest-path", str(fw / "Cargo.toml"), "--bin", binary, "--no-default-features"]
    selection = ["--features", ",".join(features)]
    env = dict(os.environ, CARGO_TARGET_DIR=directory)
    tree = ["cargo", "tree", "--frozen", "--target", target, "--manifest-path", str(fw / "Cargo.toml"),
            "-p", chip + "-bringup"]
    if chip != "fr8029d":
        tree.append("--no-default-features")
    paths = resolved_services(tree + selection, env, options)
    subprocess.run(cmd + selection, cwd=ROOT, env=env, check=True)
    path = Path(directory) / target / "release" / binary
    image = measure(path.read_bytes(), chip, rtos)
    check_symbols(options, image["board_bytes"], image["boot_bytes"])
    return dict(image, service_paths=paths, services=list(options), chip=chip, runtime="freertos" if rtos else "bare",
                binary=binary, target=target, features=features, profile="release")


def check_service(chip, rtos, options, pair, off):
    base = BASE[chip][int(rtos)]
    # Allow minor linker/compiler variation on the baseline, never
    # let a moving baseline bypass the fixed per-image ceiling.
    growth = (1024, 64) if options else (256, 8)
    limits = (base[0] + 1280, base[1] + 72)
    check_budget(pair, off if options else base, limits, growth)
    # Minimum retained state after linker alignment. A disconnected
    # feature must not appear to be a zero-cost implementation.
    minimum = {"resources": 8, "logging": 32, "diagnostics": 16}
    if pair[1] - off[1] < sum(minimum[f] for f in options):
        raise ValueError("missing service state in static RAM")


def matrix(chips, directory):
    for chip in chips:
        for rtos in (False, True):
            for options in PROFILES:
                row = build(chip, rtos, options, directory)
                pair = row["load"], row["static"]
                if not options:
                    off = pair
                try:
                    check_service(chip, rtos, options, pair, off)
                except ValueError as error:
                    raise ValueError(f"{chip}/{row['runtime']}/{options}: {error}") from error
                yield dict(row, delta_load=pair[0]-off[0], delta_static=pair[1]-off[1])


def version(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=30).strip()


def toolchain(*, cwd=ROOT):
    """Probe the requested build directory or, by default, the checker environment."""
    def query(*args):
        return version(*args, cwd=cwd)

    rust = query("rustc", "-Vv")
    host = re.search(r"^host: ([a-zA-Z0-9_.-]+)$", rust, re.M).group(1)
    lld = Path(query("rustc", "--print", "sysroot")) / "lib/rustlib" / host / "bin/rust-lld"
    # Only publish version numbers, never compiler paths or local build URLs.
    outputs = {"rustc": rust, "cargo": query("cargo", "--version"),
               "clang": query(os.environ.get("FREERTOS_CLANG", "clang"), "--version"),
               "rust-lld": query(lld, "-flavor", "gnu", "--version")}
    tools = {}
    for key, output in outputs.items():
        match = re.search(r"\b[0-9]+\.[0-9]+\.[0-9]+\b", output.splitlines()[0])
        if not match:
            raise ValueError(f"unknown {key} version")
        tools[key] = match.group()
    return tools


def tool_summary(tools):
    keys = ("rustc", "cargo", "clang", "rust-lld")
    if set(tools) != set(keys) or not all(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", tools[k]) for k in keys):
        raise ValueError("missing or invalid budget tool versions")
    return "Check environment · " + " · ".join(f"{key} {tools[key]}" for key in keys)


def summary(rows, chips, tools):
    expected = {(chip, runtime, opts) for chip in chips
                for runtime in ("bare", "freertos") for opts in PROFILES}
    keys = [(r["chip"], r["runtime"], tuple(r["services"])) for r in rows]
    if len(keys) != len(expected) or set(keys) != expected:
        raise ValueError("incomplete or duplicate budget profiles")
    lines = ["### Firmware budgets (bytes)", "", tool_summary(tools), "",
             "| Chip | Runtime | Services | Load (delta) | Static RAM (delta) | MSP | Task stacks | Diagnostics | Free RAM | Largest gap | ELF SHA-256 |",
             "|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|"]
    for r in rows:
        if not re.fullmatch(r"[a-f0-9]{64}", r.get("sha256", "")):
            raise ValueError("missing or malformed service ELF digest")
        lines.append(f"| {r['chip']} | {r['runtime']} | {','.join(r['services']) or 'off'} | "
                     f"{r['storage']} {r['load']} ({r['delta_load']:+}) | "
                     f"{r['static']} ({r['delta_static']:+}) | {r['msp']} | {r['task_stacks']} | {r['reserved_diagnostics']} | "
                     f"{r['ram']['free']} | {r['ram']['largest_gap']} | {r['sha256']} |")
    return "\n".join(lines + ["", "Task stacks overlap static RAM except on FR8029D. Reservations only.", ""])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chip", choices=BASE, action="append")
    parser.add_argument("--summary", action="store_true", help="print the validated Markdown table instead of JSON")
    args = parser.parse_args()
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="firmware-budget-") as directory:
        rows = list(matrix(args.chip or BASE, directory))
    tools = toolchain()
    report = summary(rows, args.chip or BASE, tools)
    if args.summary:
        print(report)
        return

    print(json.dumps(dict(revision=version("git", "rev-parse", "HEAD"),
                          dirty=bool(version("git", "status", "--porcelain")),
                          rustc=version("rustc", "-Vv"), tools=tools, images=rows), indent=2))


if __name__ == "__main__":
    main()
