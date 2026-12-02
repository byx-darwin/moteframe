"""Exercise the linked reset paths before board bring-up. Requires unicorn 2.1.4 and pyelftools."""
import argparse
import struct
from pathlib import Path

from elftools.elf.elffile import ELFFile
from unicorn import Uc, UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MODE_MCLASS, UC_MODE_THUMB
from unicorn.arm_const import UC_ARM_REG_MSP, UC_ARM_REG_PC, UC_CPU_ARM_CORTEX_M33

from check_images import require

SRAM, VTOR, SYSTICK, CLOCK = 0x20000000, 0xE000ED08, 0xE000E010, 0xE0053000


SCR, SLEEPONEXIT, SEVONPEND = 0xE000ED10, 1 << 1, 1 << 4


def exercise(path, rtos, clock_select, inherited_scr=0):
    core = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    core.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
    core.mem_map(SRAM, 0x8000)
    core.mem_write(SRAM, b"\xa5" * 0x8000)
    core.mem_map(0xE000E000, 0x1000)
    core.mem_write(SCR, struct.pack("<I", inherited_scr))
    core.mem_map(CLOCK, 0x1000)
    core.mem_write(CLOCK + 4, struct.pack("<I", clock_select))

    def word(address):
        return struct.unpack("<I", core.mem_read(address, 4))[0]

    def read_priority(uc, access, address, size, value, data):
        # CMSIS fr802x.h declares three implemented priority bits.
        uc.mem_write(address, struct.pack("<I", word(address) & 0xE0E0E0E0))

    core.hook_add(UC_HOOK_MEM_READ, read_priority, begin=0xE000ED1C, end=0xE000ED1C)
    with path.open("rb") as stream:
        elf = ELFFile(stream)
        for seg in elf.iter_segments():
            if seg["p_type"] == "PT_LOAD" and seg["p_filesz"]:
                core.mem_write(seg["p_paddr"], seg.data())
        symbols = {s.name: s["st_value"] for s in elf.get_section_by_name(".symtab").iter_symbols()}
        entry = elf["e_entry"]
    require(word(symbols["fr26_phase"]) == 0xA5A5A5A5, "precondition: poisoned runtime .data")
    require(word(symbols["fr26_heartbeat"]) == 0xA5A5A5A5, "precondition: poisoned BSS")

    if clock_select:
        def stop_on_clock_error(uc, address, size, data):
            if word(symbols["fr26_phase"]) == 0xB002:
                uc.emu_stop()
        core.hook_add(UC_HOOK_CODE, stop_on_clock_error)
    if rtos and not clock_select:
        # Stop on the port's real SVC instruction. Unicorn does not model the
        # FR8026D exception controller or generate periodic SysTick interrupts.
        def before_instruction(uc, address, size, data):
            if size == 2 and bytes(uc.mem_read(address, 2)) == b"\x66\xdf":
                uc.emu_stop()

        first = symbols["vStartFirstTask"] & ~1
        core.hook_add(UC_HOOK_CODE, before_instruction, begin=first, end=first + 64)
    try:
        core.emu_start(entry, 0, count=100_000)
    except Exception as error:
        pc = core.reg_read(UC_ARM_REG_PC)
        raise RuntimeError(f"{path.name} at {pc:#x}, encoding {core.mem_read(pc, 4).hex()}") from error

    phase = word(symbols["fr26_phase"])
    require(word(SCR) == inherited_scr & ~SLEEPONEXIT,
            "startup must clear inherited SLEEPONEXIT and preserve other SCR bits")
    require(word(VTOR) == 0x20002000, "startup did not install VTOR")
    require(0x20007800 < core.reg_read(UC_ARM_REG_MSP) <= 0x20008000, "MSP outside reservation")
    require(word(symbols["fr26_bus_ready"]) == word(symbols["fr26_bus_request"]) == 0,
            "unrequested bus initialization")
    if clock_select:
        require(phase == 0xB002 and word(symbols["fr26_heartbeat"]) == 0,
                "unsupported clock must stop before entering the runtime")
    elif rtos:
        pc = core.reg_read(UC_ARM_REG_PC)
        require(phase == 2 and bytes(core.mem_read(pc, 2)) == b"\x66\xdf",
                "scheduler did not reach first-task SVC")
        require(word(SYSTICK) == 7 and word(SYSTICK + 4) == 23999,
                "expected core clock, IRQ and enable with 24 MHz / 1000 Hz reload")
    else:
        require(phase == 1 and word(symbols["fr26_heartbeat"]) >= 2,
                "bare image did not reach a repeating heartbeat")
    return core, symbols


def exercise_bus(path, divider, stuck_lock=0):
    core, symbols = exercise(path, False, 0)
    def word(addr):
        return struct.unpack("<I", core.mem_read(addr, 4))[0]
    if not divider:
        for peripheral in (0x50030000, 0x50130000, 0x50110000, 0xE0052000):
            core.mem_map(peripheral, 0x1000)
        # Model the QFN32 PB output lock readback when a pin cannot be claimed.
        if stuck_lock:
            def read_lock(uc, access, address, size, value, data):
                uc.mem_write(address, struct.pack("<I", word(address) | stuck_lock))
            core.hook_add(UC_HOOK_MEM_READ, read_lock, begin=0x50110018, end=0x50110018)
    core.mem_write(CLOCK + 8, struct.pack("<I", divider))
    core.mem_write(symbols["fr26_bus_request"], struct.pack("<I", 0x49324321))
    core.emu_start(core.reg_read(UC_ARM_REG_PC) | 1, 0, count=3000)
    expected = 2 if divider else 3 if stuck_lock else 1
    require(word(symbols["fr26_bus_ready"]) == expected, "bus request status")
    if stuck_lock:
        shift = 0 if stuck_lock == 1 else 8
        require(word(0xE005204C) & (0xFF << shift) == 0, "locked route changed mux")
    elif not divider:
        require(word(0xE005204C) & 0xFFFF == 0x2222, "PB0..PB3 AF2")
        require(word(CLOCK + 0x0C) & 0xC0 == 0xC0, "both APB gates")
        require(all(word(addr + 0x2C) & 1 for addr in (0x50030000, 0x50130000)),
                "expected both hardware masters enabled")


def exercise_jedec(path, expected):
    core, symbols = exercise(path, False, 0)
    qspi = 0xE00A4000
    writes = []
    def word(addr):
        return struct.unpack("<I", core.mem_read(addr, 4))[0]
    def put(addr, value):
        core.mem_write(addr, struct.pack("<I", value))
    def observe_write(uc, access, address, size, value, data):
        writes.append((address, value))
        if expected == 4 and value & 1:
            # The controller stays busy after accepting the first command.
            put(qspi, 0x81)
    if expected != 3:
        core.mem_map(qspi, 0x1000)
        core.mem_map(0xE0052000, 0x1000)
        put(CLOCK + 0x14, 1 << 7)
        put(0xE0052164, 0x3F)
        put(qspi, 0x80000081)
        put(qspi + 4, 0x2006B)
        put(qspi + 0xA0, 0x00164037 if expected != 5 else 0)
        core.hook_add(UC_HOOK_MEM_WRITE, observe_write, begin=qspi, end=qspi + 0xFFF)
        def complete_command(uc, access, address, size, value, data):
            # Hardware clears STIG's execute bit when the command is accepted.
            put(address, word(address) & ~1)
        core.hook_add(UC_HOOK_MEM_READ, complete_command, begin=qspi + 0x90, end=qspi + 0x90)
    before = word(symbols["fr26_heartbeat"])
    put(symbols["fr26_jedec_request"], 0x4A454449)
    core.emu_start(core.reg_read(UC_ARM_REG_PC) | 1, 0, count=2_000_000 if expected == 4 else 4000)
    status = word(symbols["fr26_jedec_status"])
    require(status == expected, f"JEDEC expected {expected}, saw {status}, writes={writes}")
    require(word(symbols["fr26_jedec_id"]) == (0x00164037 if expected == 2 else 0), "JEDEC result")
    require(word(symbols["fr26_heartbeat"]) > before + 1, "heartbeat after JEDEC request")
    pair = [(qspi + 0x90, 0x9FA00000), (qspi + 0x90, 0x9FA00001)]
    require(writes == pair * {2: 2, 3: 0, 4: 1, 5: 2}[expected], "unexpected QSPI writes or retry")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bare", type=Path)
    parser.add_argument("freertos", type=Path)
    args = parser.parse_args()
    for path, rtos in ((args.bare, False), (args.freertos, True)):
        for clock_select in (0, 1):
            exercise(path, rtos, clock_select)
        exercise(path, rtos, 0, SLEEPONEXIT | SEVONPEND)
    for divider in (0, 1 << 8, 1 << 10):
        exercise_bus(args.bare, divider)
    for stuck_lock in (1, 8):
        exercise_bus(args.bare, 0, stuck_lock)
    for status in (2, 3, 4, 5):
        exercise_jedec(args.bare, status)
    print("Cortex-M33 model: both reset paths, clock rejection, bare heartbeat, dual I2C, JEDEC outcomes and FreeRTOS first-task SVC passed.")
