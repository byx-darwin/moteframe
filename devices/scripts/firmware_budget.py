"""Offline, opt-in ELF comparisons. Run with the CI model Python (pyelftools 0.32)."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
FEATURES = ("resources", "logging", "diagnostics")
PROFILES = ((), *((f,) for f in FEATURES), FEATURES)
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


def measure(blob, chip, rtos):
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(blob))
    if elf.elfclass != 32 or not elf.little_endian or elf["e_machine"] != "EM_ARM":
        raise ValueError("expected ARM ELF32")
    check_ram_sections(elf.iter_sections())
    symbols = {s.name: s for s in elf.get_section_by_name(".symtab").iter_symbols()}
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
    return dict(load=cursor - ORIGIN[chip], static=static, msp=msp, task_stacks=sum(tasks),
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
    cmd += ["--features", ",".join(features)]
    subprocess.run(cmd, cwd=ROOT, env=dict(os.environ, CARGO_TARGET_DIR=directory), check=True)
    path = Path(directory) / target / "release" / binary
    return dict(measure(path.read_bytes(), chip, rtos), chip=chip, runtime="freertos" if rtos else "bare",
                binary=binary, target=target, features=features, profile="release")


def matrix(chips, directory):
    for chip in chips:
        for rtos in (False, True):
            base = BASE[chip][int(rtos)]
            for options in PROFILES:
                row = build(chip, rtos, options, directory)
                pair = row["load"], row["static"]
                if not options:
                    off = pair
                # Allow minor linker/compiler variation on the baseline, never
                # let a moving baseline bypass the fixed per-image ceiling.
                growth = (1024, 64) if options else (256, 8)
                limits = (base[0] + 1280, base[1] + 72)
                try:
                    check_budget(pair, off if options else base, limits, growth)
                    # Minimum retained state after linker alignment. A disconnected
                    # feature must not appear to be a zero-cost implementation.
                    minimum = {"resources": 8, "logging": 32, "diagnostics": 16}
                    if pair[1] - off[1] < sum(minimum[f] for f in options):
                        raise ValueError("missing service state in static RAM")
                except ValueError as error:
                    raise ValueError(f"{chip}/{row['runtime']}/{options}: {error}") from error
                yield dict(row, delta_load=pair[0]-off[0], delta_static=pair[1]-off[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chip", choices=BASE, action="append")
    args = parser.parse_args()
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target, prefix="firmware-budget-") as directory:
        rows = list(matrix(args.chip or BASE, directory))
    def version(*args):
        return subprocess.check_output(args, cwd=ROOT, text=True).strip()
    print(json.dumps(dict(revision=version("git", "rev-parse", "HEAD"),
                          dirty=bool(version("git", "status", "--porcelain")),
                          rustc=version("rustc", "-Vv"), images=rows), indent=2))


if __name__ == "__main__":
    main()
