"""Replay the real FR8026D partition guards on an emulated M33, never a board."""
import json
from pathlib import Path
import struct
import subprocess
import tempfile

from elftools.elf.elffile import ELFFile
from unicorn import UC_ARCH_ARM, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS, UC_MODE_THUMB, Uc
from unicorn.arm_const import (
    UC_CPU_ARM_CORTEX_M33, UC_ARM_REG_LR, UC_ARM_REG_MSP, UC_ARM_REG_PC, UC_ARM_REG_R0,
)

SRAM, XIP, QSPI = 0x20000000, 0x10000000, 0xE00A4000
STOP = SRAM + 0x7FFC
LINK = """
ENTRY(replay)
SECTIONS {
  .sample 0x10006000 : { KEEP(*(.sample)) }
  .text 0x20000000 : { *(.text*) *(.ramfunc*) *(.rodata*) }
  .ARM.exidx : { *(.ARM.exidx*) }
  .data : { *(.data*) *(.bss*) }
  ASSERT(. < 0x20006000, "replay overlaps stack")
}
"""


def build(directory):
    target = "thumbv8m.main-none-eabi"
    manifest = Path(__file__).resolve().parents[2] / "Cargo.toml"
    messages = subprocess.check_output([
        "cargo", "build", "--locked", "--offline", "--release", "--target", target,
        "--manifest-path", manifest, "-p", "fr8026d-chip", "--features", "qspi",
        "--message-format=json", "--target-dir", directory / "cargo",
    ], text=True)
    libs = {item["target"]["name"]: Path(path) for item in map(json.loads, messages.splitlines())
            if item["reason"] == "compiler-artifact" for path in item["filenames"]
            if path.endswith(".rlib") and target in Path(path).parts}
    script = directory / "replay.x"
    script.write_text(LINK)
    output = directory / "replay.elf"
    subprocess.run([
        "rustc", str(Path(__file__).with_name("qspi_replay.rs")), "--edition=2024",
        "--target", target, "-Cpanic=abort", "-Copt-level=s", "-Clto",
        "--extern", f"fr8026d_chip={libs['fr8026d_chip']}",
        *(f"-Ldependency={p.parent}" for p in libs.values()),
        f"-Clink-arg=-T{script}", "-o", str(output),
    ], check=True)
    return output


def run(elf, case):
    cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
    cpu.mem_map(0xE00A0000, 4096)  # Cache disabled for the SRAM-only owner.
    for address, size in [(SRAM, 0x8000), (XIP, 0x100000), (QSPI, 4096), (0xE0052000, 8192)]:
        cpu.mem_map(address, size)
    for segment in elf.iter_segments():
        if segment["p_type"] == "PT_LOAD":
            cpu.mem_write(segment["p_vaddr"], segment.data())
    cpu.mem_write(XIP + 0x3000, bytes([0x5A]) * 8192)
    for offset in (0x3000, 0x4FFE):
        cpu.mem_write(XIP + offset, bytes([0xFF]) * 2)
    expected = cpu.mem_read(XIP, 0x100000)
    span = {6: 0x3000, 7: 0x4FFE}.get(case)
    if span is not None:
        expected[span:span + 2] = bytes([1, 2])
    if case == 8:
        expected[0x4000:0x5000] = bytes([0xFF]) * 4096

    def put(address, value):
        cpu.mem_write(address, struct.pack("<I", value))

    put(0xE0053014, 0x80)
    put(QSPI, 0x80890087)
    put(QSPI + 4, 0x2006B)
    put(QSPI + 8, 2)
    put(QSPI + 0x14, 0x101002)
    commands = []
    replies = {0x9F: 0x146085, 0x05: 0x7C, 0x35: 2}

    def get(address):
        return int.from_bytes(cpu.mem_read(address, 4), "little")

    def program(uc, access, address, size, value, data):
        if span is None or replies[5] or size != 1 or not span <= address - XIP < span + 2:
            raise AssertionError("unexpected mapped write")

    def issue(uc, access, address, size, value, data):
        if value & 1:
            op = value >> 24
            if op in replies:
                put(QSPI + 0xA0, replies[op])
            elif case >= 6 and op == 0x50:
                pass  # Volatile status write enable.
            elif case >= 6 and op == 0x01 and commands[-2:] == [0x50, 5]:
                replies[5] = get(QSPI + 0xA8)
            elif case == 8 and op == 6 and replies[5] == 0:
                replies[5] = 2
            elif case == 8 and op == 0x20 and replies[5] == 2 and get(QSPI + 0x94) == 0x4000:
                cpu.mem_write(XIP + 0x4000, bytes([0xFF]) * 4096)
                replies[5] = 0
            else:
                raise AssertionError(f"unexpected STIG command {value:#x}")
            commands.append(op)

    command = QSPI + 0x90
    cpu.hook_add(UC_HOOK_MEM_WRITE, program, begin=XIP, end=XIP + 0xFFFFF)
    cpu.hook_add(UC_HOOK_MEM_WRITE, issue, begin=command, end=command)
    cpu.hook_add(UC_HOOK_MEM_READ, lambda *_: put(command, 0), begin=command, end=command)
    cpu.reg_write(UC_ARM_REG_R0, case)
    cpu.reg_write(UC_ARM_REG_MSP, STOP - 4)
    cpu.reg_write(UC_ARM_REG_LR, STOP | 1)
    cpu.emu_start(elf.header["e_entry"], STOP, count=250000)
    if cpu.reg_read(UC_ARM_REG_PC) != STOP or cpu.reg_read(UC_ARM_REG_R0) != 1:
        raise AssertionError(f"case {case}: driver result or mapping mismatch, {commands=}")
    if (commands.count(0x9F) < 2 or not {5, 0x35}.issubset(commands) or replies[5] != 0x7C
            or expected != cpu.mem_read(XIP, 0x100000)):
        raise AssertionError(f"case {case}: invalid setup or changed NOR")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        with build(Path(tmp)).open("rb") as stream:
            image = ELFFile(stream)
            for index in range(9):
                run(image, index)
    print("6 read-only rejections, 2 page programs, 1 erase; model contents and protection match")
