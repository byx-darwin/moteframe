"""Check both unstripped FR8026D SRAM ELFs. Requires pyelftools."""
import argparse
import struct
from pathlib import Path

from elftools.elf.elffile import ELFFile

START, DATA, STACK, END = 0x20002000, 0x20005000, 0x20007800, 0x20008000


def require(value, message):
    if not value:
        raise ValueError(message)


def image_args():
    parser = argparse.ArgumentParser()
    parser.add_argument("bare", type=Path)
    parser.add_argument("freertos", type=Path)
    parser.add_argument("--profile", choices=("heartbeat", "i2c", "jedec", "full"), default="full")
    return parser.parse_args()


def inspect(path, rtos, profile):
    require(path.is_file(), f"missing linked image {path}")
    with path.open("rb") as stream:
        elf = ELFFile(stream)
        require(elf.elfclass == 32 and elf.little_endian and elf["e_machine"] == "EM_ARM",
                "expected little-endian ELF32 for Arm")
        symbols = {s.name: s["st_value"] for s in elf.get_section_by_name(".symtab").iter_symbols()
                   if s["st_shndx"] != "SHN_UNDEF"}
        vectors = elf.get_section_by_name(".vectors")
        require(vectors["sh_addr"] == START and vectors["sh_size"] == 67 * 4,
                "expected 16 exception slots and 51 external IRQ slots")
        words = struct.unpack("<67I", vectors.data())
        require(words[0] == END and symbols["__stack_bottom"] == STACK, "wrong MSP reservation")
        require(words[1] == elf["e_entry"] == symbols["Reset_Handler"] and words[1] & 1,
                "ELF entry must match the Thumb reset vector")
        require(all(words[i] == 0 for i in (8, 9, 10, 13)), "reserved vector is occupied")
        default = symbols["Default_Handler"]
        for pos, word in enumerate(words[2:], start=2):
            if pos in (8, 9, 10, 13):
                continue
            name = {11: "SVC_Handler", 14: "PendSV_Handler", 15: "SysTick_Handler"}.get(pos)
            if name and rtos:
                require(word == symbols[name] and word != default, f"incorrect {name} vector")
            else:
                require(word == default, f"unexpected handler at vector {pos}")
            require(START <= word - 1 < DATA and word & 1, "handler outside Thumb code image")

        loads = [p for p in elf.iter_segments() if p["p_type"] == "PT_LOAD"]
        for seg in loads:
            for addr, size in (("p_paddr", "p_filesz"), ("p_vaddr", "p_memsz")):
                require(START <= seg[addr] <= seg[addr] + seg[size] <= STACK, "load outside SRAM window")
        init, begin, end = (symbols[n] for n in ("__sidata", "__sdata", "__edata"))
        require(START < init and init + (end - begin) <= DATA == begin < end,
                "initial data needs separate SRAM load and execution ranges")
        require(any(p["p_vaddr"] == begin and p["p_paddr"] == init and p["p_filesz"] >= end - begin
                    for p in loads), "missing initialized data load")
        require(end <= symbols["__sbss"] <= symbols["fr26_heartbeat"] < symbols["__ebss"] <= STACK,
                "invalid BSS layout")
        for feature, names in (("i2c", ("fr26_bus_request", "fr26_bus_ready")),
                               ("jedec", ("fr26_jedec_request", "fr26_jedec_status", "fr26_jedec_id"))):
            for name in names:
                enabled = profile in (feature, "full")
                require((name in symbols) == enabled, f"{profile}: unexpected presence/absence of {name}")
                if enabled:
                    require(symbols["__sbss"] <= symbols[name] < symbols["__ebss"],
                            f"{name} outside BSS")
        for name in ("xTaskCreateStatic", "vTaskStartScheduler", "vTaskDelay", "fr26_heartbeat_task"):
            require((name in symbols) == rtos, f"unexpected scheduler linkage for {name}")
        for name in ("fr26_heartbeat_stack", "fr26_idle_stack"):
            if rtos:
                require(symbols["__sbss"] <= symbols[name] < symbols["__ebss"], f"missing static {name}")
        print(f"{path.name}: payload={sum(p['p_filesz'] for p in loads)} B, "
              f".data={end - begin} B, .bss={symbols['__ebss'] - symbols['__sbss']} B, "
              f"MSP reservation={END - STACK} B")


if __name__ == "__main__":
    args = image_args()
    inspect(args.bare, False, args.profile)
    inspect(args.freertos, True, args.profile)
