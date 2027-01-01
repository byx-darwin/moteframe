"""Validate a final mh1902t-rt ELF against an independently supplied TOML layout."""
import argparse
from dataclasses import dataclass, field
import hashlib
import io
import json
from pathlib import Path
import re
import struct
import tomllib

from devices.scripts.firmware_budget import check_ram_sections, disjoint, mapped_region
from scripts.arm_image import check_elf
from scripts.check_product import MH_TARGET, STARTUP_IRQS, check_startup_vectors


def span(pair, low, high):
    if (not isinstance(pair, (tuple, list)) or len(pair) != 2
            or any(type(n) is not int for n in pair) or not low <= pair[0] < pair[1] <= high):
        raise ValueError("invalid or out-of-bank interval")
    return pair[0], pair[1] - pair[0]


@dataclass(frozen=True)
class Layout:
    """All addresses are absolute, all ranges half-open. Tasks own BSS stack/TCB pairs."""
    flash: tuple
    image_start: int
    image_bytes: int
    ram: tuple
    msp_bytes: int
    runtime: str
    irqs: tuple
    tasks: dict = field(default_factory=dict)
    reserved: tuple = ()
    min_free_ram: int = 0
    bare_traps: bool = False

    @classmethod
    def parse(cls, raw):
        try:
            result = cls(**tomllib.loads(raw.decode("utf-8")))
        except (TypeError, ValueError) as exc:
            raise ValueError("invalid MH1902T layout declaration") from exc
        result.validate()
        return result

    def validate(self, *, simulation=False):
        """Use a separate, explicit SSRAM1 mapping for MPS2. Never infer capacity from the ELF."""
        if simulation:
            span(self.flash, 0x00100000, 0x00200000)
            floor = self.flash[0]
        else:
            span(self.flash, 0x01000000, 0x02000000)
            floor = max(self.flash[0], 0x01001000)  # ROM BOOT owns the first 4 KiB.
        _, ram_size = span(self.ram, 0x20000000, 0x20020000)
        if (any(type(n) is not int for n in (self.image_start, self.image_bytes, self.msp_bytes))
                or self.image_start % 256 or self.image_bytes < 196 or self.image_bytes % 4
                or not 0 < self.msp_bytes < ram_size or self.msp_bytes % 8
                or type(self.min_free_ram) is not int or not 0 <= self.min_free_ram <= ram_size - self.msp_bytes
                or self.ram[0] % 4 or self.ram[1] % 8 or not isinstance(self.reserved, (tuple, list))):
            raise ValueError("invalid image, VTOR or MSP limits")
        image = span((self.image_start, self.image_start + self.image_bytes), floor, self.flash[1])
        disjoint([image, *(span(r, *self.flash) for r in self.reserved)])
        if (not isinstance(self.irqs, (tuple, list))
                or any(not isinstance(name, str) or name not in STARTUP_IRQS for name in self.irqs)
                or len(set(self.irqs)) != len(self.irqs)):
            raise ValueError("unknown or repeated IRQ owner")
        if (self.runtime not in ("bare", "freertos") or not isinstance(self.tasks, dict)
                or bool(self.tasks) != (self.runtime == "freertos")):
            raise ValueError("runtime and static task inventory disagree")
        if type(self.bare_traps) is not bool or (self.bare_traps and self.runtime != "bare"):
            raise ValueError("shared traps require explicit bare ownership")
        for name, pair in self.tasks.items():
            if (not isinstance(name, str) or not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", name)
                    or not isinstance(pair, (tuple, list)) or len(pair) != 2
                    or any(type(n) is not int or n <= 0 or n % 4 for n in pair)):
                raise ValueError("expected task = [stack bytes, TCB bytes]")


def inventory(elf, policy):
    tables = [s for s in elf.iter_sections() if s["sh_type"] == "SHT_SYMTAB"]
    if len(tables) != 1 or tables[0].name != ".symtab":
        raise ValueError("expected one unstripped symbol table")
    tasks = {name + suffix: size for name, pair in policy.tasks.items()
             for suffix, size in zip(("_stack", "_tcb"), pair)}
    kernel = {"vTaskStartScheduler", "xPortStartScheduler", "xTaskCreateStatic"}
    forbidden = {"malloc", "free", "calloc", "realloc", "pvPortMalloc", "vPortFree", "xTaskCreate"}
    required = {"ReferenceVectors", "Reset", "Unexpected", "HardFault", "Svc", "PendSv", "SysTick",
                "__data_start", "__data_end", "__data_load", "__bss_start", "__bss_end",
                "__stack_bottom", "__stack_top", *tasks}
    required.update(STARTUP_IRQS[name][1] for name in policy.irqs)
    if policy.runtime == "freertos":
        required.update(kernel)
    table = {}
    objects = []
    bss = elf.get_section_index(".bss")
    for symbol in tables[0].iter_symbols():
        name = symbol.name
        if (symbol["st_shndx"] == bss and symbol["st_info"]["type"] == "STT_OBJECT"
                and symbol["st_size"] and name not in tasks):
            start = symbol["st_value"]
            objects.append((start, start + symbol["st_size"]))
        if not name or symbol["st_info"]["type"] == "STT_FILE":
            continue
        if name in forbidden or "__rust_alloc" in name:
            raise ValueError("unexpected heap or dynamic task symbol")
        if name in table and (name in required | kernel or name.endswith(("_stack", "_tcb"))):
            raise ValueError("ambiguous startup or task symbol")
        table[name] = symbol
    if (not required <= table.keys() or any(table[k]["st_shndx"] == "SHN_UNDEF" for k in required)
            or kernel & table.keys() != (kernel if policy.runtime == "freertos" else set())
            or {n for n in table if n.endswith(("_stack", "_tcb"))} != tasks.keys()):
        raise ValueError("incorrect startup, runtime or task inventory")
    for name, size in tasks.items():
        s = table[name]
        if (s["st_shndx"] != bss or s["st_info"]["type"] != "STT_OBJECT"
                or s["st_size"] != size or s["st_value"] % (8 if name.endswith("_stack") else 4)
                or not table["__bss_start"]["st_value"] <= s["st_value"]
                < s["st_value"] + size <= table["__bss_end"]["st_value"]):
            raise ValueError("wrong static task storage")
        if any(lo < s["st_value"] + size and s["st_value"] < hi for lo, hi in objects):
            raise ValueError("task overlaps another static object")
    return table, tasks


def check_segments(elf, policy, values):
    origin = policy.image_start
    end = origin + policy.image_bytes
    low, high = policy.ram
    if (values["__stack_top"] != high or values["__stack_bottom"] != high - policy.msp_bytes
            or values["__data_start"] != low):
        raise ValueError("wrong RAM base or MSP reservation")
    for name in ("data", "bss"):
        sec = elf.get_section_by_name("." + name)
        if (sec["sh_flags"] != 3 or sec["sh_addr"] % 4 or sec["sh_size"] % 4
                or values[f"__{name}_start"] != sec["sh_addr"]
                or values[f"__{name}_end"] != sec["sh_addr"] + sec["sh_size"]):
            raise ValueError("wrong startup RAM bounds")
    segments = [s for s in elf.iter_segments() if s["p_type"] == "PT_LOAD"]
    loads, copies = [], []
    file_ranges = [(0, elf["e_ehsize"]), (elf["e_phoff"], elf["e_phentsize"] * elf.num_segments()),
                   (elf["e_shoff"], elf["e_shentsize"] * elf.num_sections())]
    file_ranges += [(s["sh_offset"], s["sh_size"]) for s in elf.iter_sections()
                    if not s["sh_flags"] & 2 and s["sh_type"] not in ("SHT_NULL", "SHT_NOBITS")]
    for s in segments:
        addr, dst, size = s["p_paddr"], s["p_vaddr"], s["p_filesz"]
        alignment = s["p_align"]
        if alignment > 1 and (alignment & (alignment - 1) or (dst - s["p_offset"]) % alignment):
            raise ValueError("invalid load alignment")
        if not s["p_memsz"]:
            raise ValueError("empty load segment")
        if origin <= dst < end:
            if addr != dst or s["p_flags"] not in (4, 5) or size != s["p_memsz"]:
                raise ValueError("unexpected XIP mapping")
        elif s["p_flags"] != 6:
            raise ValueError("unexpected RAM mapping")
        if size:
            file_ranges.append((s["p_offset"], size))
            loads.append((addr, size))
            if dst == low:
                copies.append(addr)
    try:
        disjoint(file_ranges)
    except ValueError as exc:
        raise ValueError("overlapping ELF file regions") from exc
    expected = [values["__data_load"]] if values["__data_start"] < values["__data_end"] else []
    if copies != expected or values["__data_load"] % 4:
        raise ValueError("wrong startup data source")
    return dict(load_bytes=sum(n for _, n in loads), image_span=max(a+n for a, n in loads) - origin,
                static_bytes=values["__bss_end"] - low)


def inspect(data, policy, *, simulation=False):
    """Check bytes in memory without invoking a linker, simulator or board tool."""
    from elftools.elf.elffile import ELFFile

    policy.validate(simulation=simulation)
    elf = ELFFile(io.BytesIO(data))
    if (elf["e_phentsize"] != 32 or elf["e_shentsize"] != 40 or not elf["e_phnum"] or not elf["e_shnum"]
            or elf["e_phoff"] + 32 * elf["e_phnum"] > len(data)
            or elf["e_shoff"] + 40 * elf["e_shnum"] > len(data)):
        raise ValueError("invalid ELF tables")
    check_elf(elf, "mh1902t", MH_TARGET)
    table, tasks = inventory(elf, policy)
    values = {name: s["st_value"] for name, s in table.items()}
    check_ram_sections(elf.iter_sections())
    # The runtime's reset loops copy .data and clear .bss only. Unknown
    # allocations need their own initialization and budget contract.
    allowed = {".vectors", ".text", ".data", ".bss"}
    sections = [s.name for s in elf.iter_sections() if s["sh_flags"] & 2]
    if set(sections) != allowed or len(sections) != len(allowed):
        raise ValueError("unexpected startup sections")
    text = elf.get_section_by_name(".text")
    if (text is None or text["sh_type"] != "SHT_PROGBITS" or text["sh_flags"] & 7 != 6
            or text["sh_flags"] & ~0x36):  # Only ALLOC, EXECINSTR, MERGE and STRINGS.
        raise ValueError("invalid executable section")
    origin = policy.image_start
    ram = mapped_region(elf, origin, origin + policy.image_bytes, *policy.ram, table, tasks)
    result = check_segments(elf, policy, values)
    if ram["free"] < policy.min_free_ram:
        raise ValueError("insufficient RAM after static storage and MSP")
    vectors = elf.get_section_by_name(".vectors")
    if (vectors is None or vectors["sh_addr"] != origin or vectors["sh_size"] != 196
            or vectors["sh_flags"] != 2 or vectors["sh_type"] != "SHT_PROGBITS"
            or values["ReferenceVectors"] != origin or values["Reset"] != elf["e_entry"]
            or table["ReferenceVectors"]["st_shndx"] != elf.get_section_index(".vectors")):
        raise ValueError("wrong application entry or vector table")
    words = struct.unpack("<49I", vectors.data())
    check_startup_vectors(words, values, policy.irqs, bare_traps=policy.bare_traps)
    text_index = elf.get_section_index(".text")
    functions = {"Reset", "Unexpected", "HardFault", "Svc", "PendSv", "SysTick",
                 *(STARTUP_IRQS[k][1] for k in policy.irqs)}
    if policy.runtime == "freertos":
        functions.update(("vTaskStartScheduler", "xPortStartScheduler", "xTaskCreateStatic"))
    for name in functions:
        address = values[name] & ~1
        if (table[name]["st_shndx"] != text_index
                or table[name]["st_info"]["type"] != "STT_FUNC" or not values[name] & 1
                or not text["sh_addr"] <= address < address + max(2, table[name]["st_size"])
                <= text["sh_addr"] + text["sh_size"]
                or not any(s["p_type"] == "PT_LOAD" and s["p_flags"] == 5
                           and s["p_vaddr"] <= address < s["p_vaddr"] + s["p_filesz"]
                           for s in elf.iter_segments())):
            raise ValueError("handler outside executable text")
    return dict(result, sha256=hashlib.sha256(data).hexdigest(), runtime=policy.runtime,
                mapping="mps2" if simulation else "target", vtor=origin, irqs=list(policy.irqs),
                entry=words[1], data_lma=values["__data_load"], data_vma=values["__data_start"],
                msp=[values["__stack_bottom"], words[0]], tasks=policy.tasks, bare_traps=policy.bare_traps,
                image_limit=policy.image_bytes, msp_bytes=policy.msp_bytes, free_ram=ram["free"],
                task_stack_bytes=sum(pair[0] for pair in policy.tasks.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("layout", type=Path)
    parser.add_argument("elf", type=Path)
    args = parser.parse_args()
    from elftools.common.exceptions import ELFError
    try:
        report = inspect(args.elf.read_bytes(), Layout.parse(args.layout.read_bytes()))
    except (OSError, ValueError, KeyError, IndexError, TypeError, struct.error, ELFError) as error:
        parser.error(f"MH1902T ELF rejected ({type(error).__name__})")
    print(json.dumps(report, sort_keys=True))


if __name__ == "__main__":
    main()
