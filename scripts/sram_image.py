"""Exact SRAM-only ARM layout contract for the synthetic diagnostic consumer."""
import hashlib
import io
import struct

from scripts.arm_image import check_elf
from scripts.sram_cases import INPUT_BYTES, REPORT_BYTES

START = 0x20002000
TOP = 0x2000E000
STACK = 4096
IMAGE = 8192
# Offsets in the assembly reviewed with scripts/probes/sram/main.rs.
START_CALL = 18
LITERALS = {28: "__bss_start", 32: "__bss_end"}


def memory(resident):
    """Reserve both full image pages, including unused padding. No aliases."""
    from devices.scripts.firmware_budget import region
    if not 0 < resident <= IMAGE:
        raise ValueError("diagnostic exceeds image reservation")
    limits = region(START, TOP, [(START, IMAGE), (TOP - STACK, STACK)])
    return dict(reserved_image=IMAGE, stack=STACK, **limits)


def vectors(words, entry, trap):
    if (entry == trap or not all(START + 196 <= addr < TOP - STACK and addr & 1
                                  for addr in (entry, trap))):
        raise ValueError("invalid SRAM vector handler")
    expected = [TOP, entry] + [0 if i in (7, 8, 9, 10, 13) else trap for i in range(2, 49)]
    if list(words) != expected:
        raise ValueError("unexpected MSP, entry or exception vector")


def sections(elf, file_size):
    """Four exact contiguous load segments, including the zero-fill tail."""
    from devices.scripts.firmware_budget import disjoint
    expected = {".vectors": (2, 4), ".text": (6, 5), ".rodata": (2, 4),
                ".data": (3, 6), ".bss": (3, None)}
    allocated = [s for s in elf.iter_sections() if s["sh_flags"] & 2]
    if [s.name for s in allocated] != list(expected) or elf.num_segments() != 4:
        raise ValueError("unexpected diagnostic sections or segments")
    spans = [(0, elf["e_ehsize"]), (elf["e_phoff"], elf.num_segments() * elf["e_phentsize"]),
             (elf["e_shoff"], elf.num_sections() * elf["e_shentsize"])]
    seen = set()
    for s in elf.iter_sections():
        if s.name in seen:
            raise ValueError("ambiguous section")
        seen.add(s.name)
        if s["sh_type"] not in ("SHT_NULL", "SHT_NOBITS"):
            spans.append((s["sh_offset"], s["sh_size"]))
    if any(start + size > file_size for start, size in spans):
        raise ValueError("truncated ELF section")
    disjoint(spans)
    cursor = START
    for i, s in enumerate(allocated):
        size = s["sh_size"]
        flags, access = expected[s.name]
        kind = "SHT_NOBITS" if s.name == ".bss" else "SHT_PROGBITS"
        if (s["sh_flags"] != flags or s["sh_addr"] != cursor or not size or size % 4 or
                s["sh_type"] != kind or s["sh_addralign"] not in (1, 2, 4)):
            raise ValueError("unexpected section layout")
        if access:
            p = elf.get_segment(i)
            alignment = p["p_align"]
            if (p["p_type"] != "PT_LOAD" or p["p_flags"] != access or p["p_vaddr"] != cursor
                    or p["p_paddr"] != cursor or p["p_offset"] != s["sh_offset"]
                    or p["p_filesz"] != size or alignment not in (1, 2, 4)
                    or (cursor - p["p_offset"]) % alignment
                    or p["p_memsz"] != size + (REPORT_BYTES if s.name == ".data" else 0)):
                raise ValueError("not an in-place SRAM load")
        cursor += size
    if (allocated[0]["sh_size"] != 196 or allocated[3]["sh_size"] != INPUT_BYTES
            or allocated[4]["sh_size"] != REPORT_BYTES or cursor > TOP - STACK):
        raise ValueError("SRAM resident budget or mailbox size")
    return {s.name: s for s in allocated}


def symbols(elf, areas):
    """Fail closed on a moved, undefined, aliased or ambiguous entry."""
    tables = [s for s in elf.iter_sections() if s["sh_type"] == "SHT_SYMTAB"]
    if len(tables) != 1 or tables[0].name != ".symtab":
        raise ValueError("missing diagnostic symbols")
    required = {"Reset", "Parked", "Trap", "__stack_top", "__stack_bottom",
                "__bss_start", "__bss_end", "OBSERVATIONS", "RECEIPT"}
    lookup = {elf.get_section_index(k): s for k, s in areas.items()}
    values = {}
    for sym in tables[0].iter_symbols():
        name, value, index = sym.name, sym["st_value"], sym["st_shndx"]
        kind = sym["st_info"]["type"]
        if not name or kind == "STT_FILE":
            continue
        if (name in {"malloc", "calloc", "realloc", "free", "pvPortMalloc", "xTaskCreate"}
                or "__rust_alloc" in name or index == "SHN_UNDEF"):
            raise ValueError("unexpected allocation or unresolved symbol")
        if name in ("__stack_top", "__stack_bottom"):
            if index != "SHN_ABS":
                raise ValueError("invalid stack symbol")
        else:
            sec = lookup.get(index)
            if sec is None:
                raise ValueError("symbol outside SRAM")
            address = value
            if kind == "STT_FUNC":
                if sec.name != ".text" or not value & 1:
                    raise ValueError("non-Thumb or non-code function")
                address &= ~1
            size = max(1, sym["st_size"]) if name != "__bss_end" else 0
            if not sec["sh_addr"] <= address <= address + size <= sec["sh_addr"] + sec["sh_size"]:
                raise ValueError("symbol outside section")
        if name in required:
            if name in values or sym["st_info"]["bind"] != "STB_GLOBAL":
                raise ValueError("ambiguous owner")
            if name in ("Reset", "Parked", "Trap") and kind != "STT_FUNC":
                raise ValueError("unexpected handler")
            if name in ("OBSERVATIONS", "RECEIPT") and (
                    kind != "STT_OBJECT" or sym["st_size"] != sec["sh_size"]):
                raise ValueError("mailbox mismatch")
            values[name] = value
    data, bss = areas[".data"]["sh_addr"], areas[".bss"]["sh_addr"]
    if (values.keys() != required or values["__stack_top"] != TOP or values["__stack_bottom"] != TOP - STACK
            or values["OBSERVATIONS"] != data or values["RECEIPT"] != bss or values["__bss_start"] != bss
            or values["__bss_end"] != bss + REPORT_BYTES or values["Reset"] != START + 197
            or elf["e_entry"] != values["Reset"] or values["Parked"] in (values["Reset"], values["Trap"])):
        raise ValueError("wrong startup, stack or mailbox ownership")
    vectors(struct.unpack("<49I", areas[".vectors"].data()), values["Reset"], values["Trap"])
    return tables[0], values


def targets(elf, areas, table):
    """Check post-link targets, including split Thumb-2 data addresses."""
    from elftools.elf.relocation import RelocationSection
    groups = [r for r in elf.iter_sections() if isinstance(r, RelocationSection)]
    if {r.name for r in groups} != {".rel.text", ".rel.vectors"}:
        raise ValueError("missing or unexpected diagnostic relocations")
    for group in groups:
        section = areas[group.name[4:]]
        if (group["sh_type"] != "SHT_REL" or group["sh_link"] != elf.get_section_index(".symtab")
                or group["sh_info"] != elf.get_section_index(section.name) or group["sh_entsize"] != 8):
            raise ValueError("unexpected relocation table")
        used, halves = set(), {}
        literals, start_call = {}, False
        data = section.data()
        for rel in group.iter_relocations():
            address, kind = rel["r_offset"], rel["r_info_type"]
            offset = address - section["sh_addr"]
            if (address % 2 or not 0 <= offset <= len(data) - 4 or used.intersection((address, address+2))
                    or not 0 < rel["r_info_sym"] < table.num_symbols()):
                raise ValueError("invalid SRAM relocation")
            used.update((address, address + 2))
            sym = table.get_symbol(rel["r_info_sym"])
            value = sym["st_value"]
            a, b = struct.unpack_from("<HH", data, offset)
            if kind == 2:  # R_ARM_ABS32. This image uses no absolute addends.
                ok = (START <= value <= TOP and address % 4 == 0 and (a | b << 16) == value)
                if section.name == ".text":
                    literals[offset] = sym.name
            elif section.name != ".text":
                ok = False
            elif kind in (10, 30):  # Thumb call / 24-bit jump
                if offset == START_CALL and kind == 10:
                    start_call = True
                sign = a >> 10 & 1
                bits = ((1 ^ sign ^ (b >> 13 & 1)) << 23 | (1 ^ sign ^ (b >> 11 & 1)) << 22
                        | (a & 1023) << 12 | (b & 2047) << 1)
                ok = (a & 0xf800 == 0xf000 and b & 0xd000 == (0xd000 if kind == 10 else 0x9000)
                      and sym["st_info"]["type"] == "STT_FUNC"
                      and address + 4 + bits - (sign << 24) == value - 1)
            elif kind in (47, 48):  # Thumb absolute MOVW / MOVT
                decoded = (a & 15) << 12 | (a >> 10 & 1) << 11 | (b >> 12 & 7) << 8 | b & 255
                key = (rel["r_info_sym"], (b >> 8) & 15)
                ok = (START <= value < TOP - STACK and not b & 0x8000
                      and a & 0xfbf0 == (0xf240 if kind == 47 else 0xf2c0)
                      and decoded == (value & 65535 if kind == 47 else value >> 16))
                if kind == 47:
                    ok = ok and key not in halves
                    halves[key] = address
                else:
                    ok = ok and halves.pop(key, address) < address
            else:
                ok = False
            if not ok:
                raise ValueError("unexpected resolved ARM target")
        if halves or not used:
            raise ValueError("incomplete SRAM relocation pairs")
        if section.name == ".text" and (literals != LITERALS or not start_call):
            raise ValueError("incomplete Reset relocation evidence")
        if section.name == ".vectors":
            slots = {START + 4*i + k for i in range(49) if i not in (7, 8, 9, 10, 13) for k in (0, 2)}
            if used != slots:
                raise ValueError("incomplete vector relocations")


def inspect(raw, *, ram_bytes=65536):
    """Admit only the standalone consumer. Do not infer real SRAM capacity."""
    from elftools.elf.elffile import ELFFile
    if not TOP <= 0x20000000 + ram_bytes <= 1 << 32:
        raise ValueError("insufficient simulated SRAM")
    elf = ELFFile(io.BytesIO(raw))
    check_elf(elf, "mh1902t", "thumbv7m-none-eabi")
    areas = sections(elf, len(raw))
    table, values = symbols(elf, areas)
    targets(elf, areas, table)
    for name in (".rodata", ".data"):
        if any(0x01000000 <= word < 0x02000000 for word, in struct.iter_unpack("<I", areas[name].data())):
            raise ValueError("unexpected XIP word in SRAM constants")
    text = areas[".text"]
    # The two PC-relative loads below fetch the .ltorg words at 28/32.
    # Check the startup instructions independently of the relocation records.
    reset = bytes.fromhex("72b6 0648 0649 0022 8842 02d2 40f8042b fae7")
    if (text.data()[:START_CALL] != reset or values["Parked"] != values["Reset"] + START_CALL + 4
            or values["Trap"] != values["Parked"] + 2):
        raise ValueError("unexpected Reset instructions or trap positions")
    for label in ("Parked", "Trap"):
        offset = values[label] - 1 - text["sh_addr"]
        if text.data()[offset:offset+2] != bytes.fromhex("fe e7"):
            raise ValueError("unexpected terminal handler")
    resident = values["__bss_end"] - START
    payload = b"".join(s.data() for s in elf.iter_segments())
    return dict(load_sha256=hashlib.sha256(payload).hexdigest(),
                entry=values["Reset"], trap=values["Trap"], parked=values["Parked"],
                text_end=areas[".rodata"]["sh_addr"], input=values["OBSERVATIONS"],
                output=values["RECEIPT"], load=values["RECEIPT"] - START,
                resident=resident, start=START, top=TOP, **memory(resident))


def negative_cases(raw):
    """Corrupt one property of the linked image at a time. Never execute mutations."""
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(raw))
    checked = inspect(raw)
    symbols = elf.get_section_by_name(".symtab")
    text = elf.get_section_by_name(".text")
    code = text["sh_offset"]
    vector = elf.get_section_by_name(".vectors")["sh_offset"]
    program = elf["e_phoff"] + elf["e_phentsize"]
    xip = 0x01001000
    mutations = {
        "entry": (24, xip + 1),
        "thumb": (vector + 4, checked["entry"] - 1),
        "msp": (vector, TOP + 8),
        "fault": (vector + 12, xip + 1),
        "reserved": (vector + 28, checked["trap"]),
        "irq": (vector + 48 * 4, xip + 1),
        "text-vma": (program + 8, xip),
        "text-lma": (program + 12, xip),
        "write-execute": (program + 24, 7),
        "load-overlap": (program + 4, vector),
        "stack-collision": (program + 20, TOP - START),
        "constant": (elf.get_section_by_name(".rodata")["sh_offset"], xip),
        "initialized-data": (elf.get_section_by_name(".data")["sh_offset"], xip),
        "exception-code": (code + checked["trap"] - 1 - text["sh_addr"], 0),
    }
    for i, s in enumerate(symbols.iter_symbols()):
        if s.name in ("__stack_bottom", "Reset", "Trap", "__bss_end", "OBSERVATIONS"):
            mutations["symbol-" + s.name] = (symbols["sh_offset"] + i * symbols["sh_entsize"] + 4, xip + 1)
    records = elf.get_section_by_name(".rel.text")
    # Make sure removing the evidence cannot hide a redirected literal.
    table = elf["e_shoff"] + elf.get_section_index(".rel.text") * elf["e_shentsize"]
    corruptions = {}
    for index, r in enumerate(records.iter_relocations()):
        relative = r["r_offset"] - text["sh_addr"]
        if relative in (START_CALL, min(LITERALS)):
            packet = bytearray(raw)
            pos = records["sh_offset"] + index * 8
            end = records["sh_offset"] + records["sh_size"]
            packet[pos:end] = packet[pos + 8:end] + bytes(8)
            struct.pack_into("<I", packet, table + 20, records["sh_size"] - 8)
            if relative in LITERALS:
                corruptions["missing-literal"] = bytes(packet)
                struct.pack_into("<I", packet, code + relative, xip)
                corruptions["unrelocated-xip"] = bytes(packet)
            else:
                corruptions["missing-startup-call"] = bytes(packet)
        if r["r_info_type"] in (2, 10, 48):
            offset = code + r["r_offset"] - text["sh_addr"]
            mutations[f"address-{r['r_info_type']}"] = (offset, xip)
    mutations["irq-mask"] = (code, 0x4806bf00)  # nop instead of cpsid i
    if len(mutations) != 23 or len(corruptions) != 3:
        raise ValueError("incomplete ELF fault injection")
    for fault, (offset, value) in mutations.items():
        corrupted = bytearray(raw)
        struct.pack_into("<I", corrupted, offset, value)
        corruptions[fault] = bytes(corrupted)
    for fault, corrupted in corruptions.items():
        try:
            inspect(corrupted)
        except ValueError:
            continue
        raise ValueError(f"unexpected acceptance of {fault}")
    try:
        inspect(raw, ram_bytes=32768)
    except ValueError:
        return sorted([*corruptions, "short-ram"])
    raise ValueError("accepted undersized SRAM")


def replay(raw, layout, item):
    """Execute this exact ELF. Map only the two image pages and the stack."""
    from elftools.elf.elffile import ELFFile
    from unicorn import (UC_ARCH_ARM, UC_ERR_FETCH_UNMAPPED, UC_ERR_READ_UNMAPPED, UC_ERR_WRITE_UNMAPPED,
                         UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MEM_WRITE,
                         UC_MODE_MCLASS, UC_MODE_THUMB, UC_PROT_READ, UC_PROT_WRITE, Uc, UcError)
    from unicorn.arm_const import (UC_ARM_REG_MSP, UC_ARM_REG_PC, UC_CPU_ARM_CORTEX_M3)
    from scripts.sram_cases import check_report

    cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M3)
    cpu.mem_map(START, IMAGE)
    cpu.mem_map(TOP - STACK, STACK, UC_PROT_READ | UC_PROT_WRITE)
    for segment in ELFFile(io.BytesIO(raw)).iter_segments():
        cpu.mem_write(segment["p_vaddr"], segment.data())
    cpu.mem_write(layout["input"], item.request)
    output = layout["output"]
    cpu.mem_write(output, b"\xa5" * REPORT_BYTES)
    cpu.reg_write(UC_ARM_REG_MSP, TOP)
    low = TOP
    cleared = 0

    def instruction(machine, pc, size, _):
        nonlocal low
        sp = machine.reg_read(UC_ARM_REG_MSP)
        if not (START+196 <= pc < pc+size <= layout["text_end"] and
                TOP - STACK <= sp <= TOP and sp % 4 == 0):
            raise ValueError("out-of-bounds PC or MSP")
        low = min(low, sp)

    def access(machine, operation, addr, size, value, _):
        nonlocal cleared
        if TOP - STACK <= addr < addr + size <= TOP:
            return
        if operation == UC_MEM_WRITE:
            if not output <= addr < addr+size <= output+REPORT_BYTES:
                raise ValueError("unexpected write outside receipt and stack")
            if cleared < REPORT_BYTES:
                if size != 4 or addr != output + cleared or value != 0:
                    raise ValueError("missing SRAM zero initialization")
                cleared += size
        elif not START <= addr < addr+size <= output+REPORT_BYTES:
            raise ValueError("unexpected read outside diagnostic image")

    cpu.hook_add(UC_HOOK_CODE, instruction)
    cpu.hook_add(UC_HOOK_MEM_WRITE, access)
    # Only padding inside the two image pages needs a read guard. Include
    # starts of crossing loads. Other gaps, XIP and MMIO are all unmapped.
    # Hooking every valid read in Unicorn 2.1.4 can change Thumb execution.
    cpu.hook_add(UC_HOOK_MEM_READ, access, begin=output + REPORT_BYTES - 7, end=START + IMAGE - 1)
    try:
        cpu.emu_start(layout["entry"], layout["parked"] & ~1, count=100_000)
    except UcError as exc:
        reason = {UC_ERR_READ_UNMAPPED: "unmapped read", UC_ERR_WRITE_UNMAPPED: "unmapped write",
                  UC_ERR_FETCH_UNMAPPED: "unmapped fetch"}.get(exc.errno, "ARM diagnostic fault")
        raise ValueError(f"{reason} during {item.name}") from exc
    if (cpu.reg_read(UC_ARM_REG_PC) != layout["parked"] - 1 or cleared != REPORT_BYTES
            or cpu.reg_read(UC_ARM_REG_MSP) != TOP):
        raise ValueError("diagnostic failed to finish in SRAM")
    check_report(item, bytes(cpu.mem_read(output, REPORT_BYTES)))
    return TOP - low


def guard_cases(raw, layout, item):
    """Exercise access guards in disposable CPU instances with synthetic Thumb loads."""
    from elftools.elf.elffile import ELFFile
    offset = ELFFile(io.BytesIO(raw)).get_section_by_name(".text")["sh_offset"]
    rejected = []

    def reject(candidate, name, op, addr, reason):
        # Reset is four-byte aligned. LDR r0,[pc,#4] takes a test address
        # from offset 8. One following instruction violates the given guard.
        model = bytearray(raw)
        struct.pack_into("<HHHHI", model, offset, 0x4801, op, 0xbf00, 0xe7fe, addr)
        try:
            replay(model, candidate, item)
        except ValueError as exc:
            if not str(exc).startswith(reason):
                raise ValueError(f"wrong SRAM guard for {name}") from exc
        else:
            raise ValueError(f"failed SRAM guard for {name}")
        rejected.append(name)

    # On a full page an access may fault before a padding hook runs. Also
    # exercise that boundary with a synthetic receipt ending at the page edge.
    for prefix, candidate in (("", layout), ("full-", dict(layout, output=START + IMAGE - REPORT_BYTES))):
        end = candidate["output"] + REPORT_BYTES
        fault = "unmapped" if end == START + IMAGE else "unexpected"
        reject(candidate, prefix + "read-gap", 0x6801, end, fault + " read")
        reject(candidate, prefix + "read-crossing", 0x6801, end - 2, fault + " read")
        reject(candidate, prefix + "write-gap", 0x6001, end, fault + " write")
    reject(layout, "read-xip", 0x6801, 0x01001000, "unmapped read")
    reject(layout, "read-peripheral", 0x6801, 0x40000000, "unmapped read")
    reject(layout, "fetch-xip", 0x4700, 0x01001001, "unmapped fetch")
    reject(layout, "overwrite-input", 0x6001, layout["input"], "unexpected write")
    reject(layout, "overwrite-text", 0x6001, layout["entry"] - 1, "unexpected write")
    reject(layout, "stack-overrun", 0x4685, TOP - STACK - 4, "out-of-bounds PC or MSP")
    reject(layout, "execute-data", 0x4700, layout["input"] | 1, "out-of-bounds PC or MSP")
    return rejected
