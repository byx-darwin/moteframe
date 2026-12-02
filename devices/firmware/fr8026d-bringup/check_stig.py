"""Run the FR8026D maintenance image's SRAM-only NOR read routine on a Cortex-M33."""
import argparse
import struct
from elftools.elf.elffile import ELFFile
from unicorn import UC_ARCH_ARM, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS, UC_MODE_THUMB, Uc
from unicorn.arm_const import (
    UC_CPU_ARM_CORTEX_M33, UC_ARM_REG_LR, UC_ARM_REG_MSP, UC_ARM_REG_PC,
    UC_ARM_REG_PRIMASK, UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3,
)

BASE = 0x20000000
END = BASE + 0x18000
QSPI = 0xE00A4000


def routine(path):
    with open(path, "rb") as stream:
        elf = ELFFile(stream)
        sym = elf.get_section_by_name(".symtab").get_symbol_by_name("fr26_stig_read")[0]
        section = elf.get_section(sym["st_shndx"])
        entry = sym["st_value"] & ~1
        size = sym["st_size"]
        assert BASE <= entry < entry + size <= END, "STIG code or its literal pool outside SRAM"
        offset = entry - section["sh_addr"]
        return entry, section.data()[offset:offset + size]


def replay(entry, code, mode, mask, opcode):
    cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
    cpu.mem_map(BASE, END - BASE)
    cpu.mem_map(QSPI, 0x1000)
    cpu.mem_write(entry, code)
    # Model a board with powered SRAM1. No XIP page is mapped during the command.
    output, stack = END - 0x110, END - 0x20
    ret, stall = BASE + 0x100, BASE + 0x180
    assert entry + len(code) <= output and stall + 2 <= entry
    def put(address, value):
        cpu.mem_write(address, struct.pack("<I", value))
    put(QSPI, 0 if mode == "busy-before" else 0x80000000)
    put(QSPI + 0xa0, 0x00146085)
    put(QSPI + 0xa4, 0x24681357)
    commands = []
    def issue(machine, access, address, size, value, data):
        assert machine.reg_read(UC_ARM_REG_PRIMASK) == 1
        commands.append(value)
        if value & 1 and mode == "busy-after":
            put(QSPI, 0)
    # The write hook runs before the write. Model completion when software
    # first reads the command register after issuing EXECUTE.
    def status(machine, access, address, size, value, data):
        if commands and mode == "ready":
            put(QSPI + 0x90, opcode)
    cpu.hook_add(UC_HOOK_MEM_WRITE, issue, begin=QSPI + 0x90, end=QSPI + 0x90)
    cpu.hook_add(UC_HOOK_MEM_READ, status, begin=QSPI + 0x90, end=QSPI + 0x90)
    for reg, value in [(UC_ARM_REG_MSP, stack), (UC_ARM_REG_PRIMASK, mask),
                       (UC_ARM_REG_R0, opcode), (UC_ARM_REG_R1, 0x1008),
                       (UC_ARM_REG_R2, output), (UC_ARM_REG_R3, stall | 1),
                       (UC_ARM_REG_LR, ret | 1)]:
        cpu.reg_write(reg, value)
    expected = ret if mode == "ready" else stall
    cpu.emu_start(entry | 1, expected, count=1_000_000)
    assert cpu.reg_read(UC_ARM_REG_PC) == expected, (mode, "did not reach safe exit")
    assert commands == ([] if mode == "busy-before" else [opcode, opcode | 1])
    assert cpu.reg_read(UC_ARM_REG_PRIMASK) == (mask if mode == "ready" else 1)
    if mode == "ready":
        assert struct.unpack("<II", cpu.mem_read(output, 8)) == (0x146085, 0x24681357)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument("elf")
    entry, code = routine(parser.parse_args().elf)
    for mode in ["ready", "busy-before", "busy-after"]:
        for mask in [0, 1]:
            for command in [0x9fa00000, 0x48fa0080]:
                replay(entry, code, mode, mask, command)
    print("12 SRAM STIG replays passed (JEDEC/OTP, IRQ mask, ready and timeout).")
