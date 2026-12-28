"""Run the FR8029DP FreeRTOS GATT Client ELF against a synthetic ATT peer."""

if not __debug__:
    raise SystemExit("GATT replay requires assertions (remove -O or PYTHONOPTIMIZE)")

import argparse
import hashlib
import io
import os
from dataclasses import dataclass
from pathlib import Path
import struct
import sys
from typing import Optional
from zlib import crc32

from elftools.elf.elffile import ELFFile
from unicorn import (
    UC_ARCH_ARM, UC_HOOK_CODE, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE,
    UC_MODE_MCLASS, UC_MODE_THUMB, Uc,
)
from unicorn.arm_const import (
    UC_ARM_REG_CONTROL, UC_ARM_REG_LR, UC_ARM_REG_MSP, UC_ARM_REG_PC,
    UC_ARM_REG_PSP, UC_ARM_REG_R0, UC_CPU_ARM_CORTEX_M33,
)

sys.path.insert(0, str(Path(__file__).resolve().parents[4]))
from scripts.device_evidence import gatt_replay, gatt_summary

SRAM_START, SRAM_END = 0x20000000, 0x20018000
BB, PK = 0x40000000, 0x40010000
CLOCKS, SYST, DWT = 0xe0053000, 0xe000e010, 0xe0001004
CLOCK_MASK = 0x0fff_ffff
SCAN, CONNECT, DATA = 0x020a, 0x060e, 2
TX_DONE = 0x8000
PEER = bytes.fromhex("0708090a0bc7")
ACCESS_ADDRESS = 0x9a328370
SERVICE = bytes.fromhex("2f8029d27ff748b0a64ed6ebc735b251")[::-1]
VALUE = bytes.fromhex("2f8029d37ff748b0a64ed6ebc735b251")[::-1]
FIRST_HANDLE, VALUE_HANDLE, CCCD_HANDLE = 10, 12, 13
PATTERN = bytes(range(1, 28))


def reply_to_att(request):
    if request == b"\x02\x17\x00":
        return [b"\x03\x17\x00"]
    if request == bytes.fromhex("060100ffff0028") + SERVICE:
        return [bytes([7, FIRST_HANDLE, 0, CCCD_HANDLE, 0])]
    if request == bytes([8, FIRST_HANDLE, 0, CCCD_HANDLE, 0, 3, 0x28]):
        return [bytes([9, 21, FIRST_HANDLE + 1, 0, 0x1a, VALUE_HANDLE, 0]) + VALUE]
    if request[0] in (6, 8):
        return [bytes([1, request[0], request[1], request[2], 10])]
    if request == bytes([4, CCCD_HANDLE, 0, CCCD_HANDLE, 0]):
        return [bytes([5, 1, CCCD_HANDLE, 0, 2, 0x29])]
    if request == bytes([0x0a, VALUE_HANDLE, 0]):
        return [b"\x0bFR29READ"]
    if request == bytes([0x12, CCCD_HANDLE, 0, 1, 0]):
        return [b"\x13"]
    if request[:3] == bytes([0x12, VALUE_HANDLE, 0]):
        data = request[3:]
        notify = bytes([0x1b, VALUE_HANDLE, 0])
        if data == PATTERN[:20]:
            return [b"\x13", notify + data]
        if data == b"\xa1\x01":
            return [b"\x13", notify + PATTERN[:20], notify + PATTERN[20:]]
    raise AssertionError(f"unexpected ATT request {request.hex()}")


@dataclass
class Slot:
    index: int
    mode: int
    start: int
    control: int
    tx: Optional[tuple[int, int, bytes]] = None
    injected: bool = False


class ClientStackCheck:
    def __init__(self, path):
        self.cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        self.cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
        for start, length in (
            (SRAM_START, SRAM_END - SRAM_START), (BB, 0x14000),
            (0xe0000000, 0x10000), (CLOCKS, 0x3000), (0x500a0000, 0x1000),
        ):
            self.cpu.mem_map(start, length)

        image = path.read_bytes()
        self.elf_digest = hashlib.sha256(image).hexdigest()
        with io.BytesIO(image) as source:
            elf = ELFFile(source)
            if elf.elfclass != 32 or not elf.little_endian or elf["e_machine"] != "EM_ARM":
                raise ValueError("expected a little-endian ARM ELF32")
            table = elf.get_section_by_name(".symtab")
            if table is None:
                raise ValueError("expected an ELF with symbols")
            self.symbols = {s.name: s["st_value"] for s in table.iter_symbols()}
            stacks = table.get_symbol_by_name("heartbeat_stack")
            required = {"fr29dp_ble_service_timing", "fr29dp_psram_command"}
            if not stacks or not required.issubset(self.symbols):
                raise ValueError("expected the FreeRTOS GATT Client image with PSRAM and BLE service timing")
            self.stack_bottom = stacks[0]["st_value"]
            self.stack_size = stacks[0]["st_size"]
            self.stack_top = self.stack_bottom + self.stack_size
            assert SRAM_START <= self.stack_bottom < self.stack_top <= SRAM_END
            for segment in elf.iter_segments():
                if segment["p_type"] == "PT_LOAD" and segment["p_filesz"]:
                    address = segment["p_paddr"]
                    assert SRAM_START <= address < address + segment["p_filesz"] <= SRAM_END
                    self.cpu.mem_write(address, segment.data())

        self.lowest_psp = self.stack_top
        self.tick = CLOCK_MASK - 20
        self.resets = 0
        self.rx_index = 0
        self.pending = None
        self.live_tx = None
        self.att_requests = []
        self.completed_tx = None
        self.statuses = []
        self.armed = False
        self.request = self.symbols["fr29dp_central_request"]

    def read(self, address, width=4):
        return int.from_bytes(self.cpu.mem_read(address, width), "little")

    def write(self, address, value, width=4):
        self.cpu.mem_write(address, value.to_bytes(width, "little"))

    def packet(self, header, body, link):
        descriptor = PK + 0xc40 + 36 * self.rx_index
        owner = self.read(descriptor, 2)
        assert not owner & TX_DONE, "RX ring full"
        buffer = self.read(descriptor + 0x14, 2)
        self.cpu.mem_write(PK + buffer, body)
        self.cpu.mem_write(
            descriptor + 2, struct.pack("<HHHIH", 0, header, 0, self.tick & CLOCK_MASK, link << 11 | 400),
        )
        self.write(descriptor, owner | TX_DONE, 2)
        self.rx_index = (self.rx_index + 1) % 6

    def inject(self, slot):
        if slot.mode == SCAN:
            record = PK + 0xc40 + 36 * self.rx_index
            if not self.read(record, 2) & TX_DONE:
                self.packet(0x0640, PEER, 0)
        elif slot.mode == CONNECT:
            self.packet(0x0640, PEER, 0)
            self.write(PK + 0xd18, TX_DONE, 2)
        else:
            self.packet(1, b"", 1)
            if slot.tx is not None:
                descriptor, header, frame = slot.tx
                if header & 3 == 2:
                    assert len(frame) == self.frame_length(frame)
                    att = frame[4:]
                    self.att_requests.append(att)
                    for response in reply_to_att(att):
                        acl = struct.pack("<HH", len(response), 4) + response
                        self.packet(len(acl) << 8 | 2, acl, 1)
                next_link = self.read(descriptor, 2)
                self.write(slot.control + 0x24, next_link & 0x3fff, 2)
                self.write(descriptor, next_link | TX_DONE, 2)
                self.completed_tx = (header & 3, frame)
                self.live_tx = None
        slot.injected = True

    @staticmethod
    def frame_length(frame):
        payload_length, channel = struct.unpack_from("<HH", frame)
        assert channel == 4
        return payload_length + 4

    def read_radio(self, _, access, address, size, value, user):
        if address == BB + 0x100:
            self.write(address, self.tick & CLOCK_MASK)
        elif address == BB and self.resets:
            self.write(address, self.read(address) & 0x7fff_ffff)
        elif address == BB + 0x1c and self.pending is not None:
            slot = self.pending
            elapsed = (self.tick - slot.start) & CLOCK_MASK
            if 6 <= elapsed < 80 and not slot.injected:
                self.inject(slot)
            end = 9 if slot.mode == DATA else 40
            if end <= elapsed < 100:
                self.write(PK + 16 * slot.index, (0 if slot.mode == DATA else 0x2800) | 0x1a, 2)
                self.write(BB + 0x24, slot.index << 24 | 2)
                self.write(address, TX_DONE)

    def write_radio(self, _, access, address, size, value, user):
        if address == BB + 0x100 and value >> 31:
            self.tick += 1
        elif address == BB + 0x28:
            self.rx_index = 0
        elif address == BB + 0x110:
            assert self.pending is None and value & 0x8000_0000
            index = value & 15
            fields = struct.unpack("<8H", self.cpu.mem_read(PK + 16 * index, 16))
            control = PK + fields[4] * 4
            mode = self.read(control, 2)
            assert (mode, fields[0]) in ((SCAN, 0x2802), (CONNECT, 0x2802), (DATA, 2))
            if mode == CONNECT:
                request = ACCESS_ADDRESS.to_bytes(4, "little") + bytes.fromhex(
                    "9a785602000018000000f401ffffffff1f0b"
                )
                assert self.cpu.mem_read(PK + 0x1984, 22) == request
            tx = None
            if mode == DATA:
                head = PK + self.read(control + 0x24, 2) * 4
                assert head in (PK + 0xd18, PK + 0xd28)
                if not self.read(head, 2) & TX_DONE:
                    header = self.read(head + 2, 2)
                    frame = bytes(self.cpu.mem_read(PK + self.read(head + 4, 2), header >> 8))
                    assert header & 3 in (2, 3) and 0 < len(frame) <= 27
                    tx = (head, header, frame)
                    if self.live_tx is None:
                        self.live_tx = tx
                    else:
                        assert self.live_tx == tx
            self.pending = Slot(index, mode, fields[1] + (fields[2] << 16), control, tx)
        elif address == BB + 0x20 and value == TX_DONE:
            self.write(BB + 0x1c, 0)
            self.pending = None
        elif address == BB and value == 0x8000_0000:
            self.resets += 1
            self.pending = None

    def arm(self):
        assert self.read(self.symbols["fr29dp_phase"]) == 3
        self.armed = True
        # Synthetic trim bytes for the simulated radio registers.
        trim = bytearray(160)
        trim[0], trim[0x86], trim[0x5d], trim[0x6c] = 7, 2, 4, 1
        trim[0x9c:] = struct.pack("<I", crc32(trim[:0x9c]))
        self.cpu.mem_write(self.symbols["fr29dp_scan_trim"], bytes(trim))
        self.write(self.symbols["fr29dp_scan_timing"], 0x01234567)
        request = struct.pack("<6sH3I", PEER, 1, ACCESS_ADDRESS, 0x56789a, 47)
        self.cpu.mem_write(self.request, request)
        self.write(self.symbols["fr29dp_ble_gap_limit_us"], 1_000_000)
        self.cpu.mem_write(self.symbols["fr29dp_scan_command"], b"GTC1")

    def clock(self, _, access, address, size, value, user):
        self.write(address, (self.read(address) + 1440) & 0xffff_ffff)

    def systick(self, _, access, address, size, value, user):
        self.write(SYST, self.read(SYST) | (1 << 16))

    def observe_status(self, _, access, address, size, value, user):
        self.statuses.append(value)
        if len(self.statuses) >= 3:
            self.cpu.emu_stop()

    def track(self, _, pc, size, user):
        if self.cpu.reg_read(UC_ARM_REG_CONTROL) & 2:
            self.lowest_psp = min(self.lowest_psp, self.cpu.reg_read(UC_ARM_REG_PSP))

    def task_entry(self, _, pc, size, user):
        # Run the actual firmware task on its linked stack. The fixture stands
        # in for task selection and tick delays.
        assert self.read(self.symbols["fr29dp_phase"]) == 2
        self.cpu.mem_write(self.stack_bottom, b"\xa5" * self.stack_size)
        self.cpu.reg_write(UC_ARM_REG_MSP, self.symbols["__stack_top"])
        self.cpu.reg_write(UC_ARM_REG_PSP, self.stack_top)
        self.cpu.reg_write(UC_ARM_REG_CONTROL, 2)
        self.cpu.reg_write(UC_ARM_REG_PC, self.symbols["fr29dp_heartbeat_task"] | 1)

    def heartbeat(self, _, pc, size, user):
        if not self.armed:
            self.arm()
        self.cpu.reg_write(UC_ARM_REG_R0, 0)
        self.cpu.reg_write(UC_ARM_REG_PC, self.cpu.reg_read(UC_ARM_REG_LR))

    def skip_delay(self, _, pc, size, user):
        assert self.cpu.reg_read(UC_ARM_REG_R0) == 100
        self.cpu.reg_write(UC_ARM_REG_PC, self.cpu.reg_read(UC_ARM_REG_LR))

    def run(self):
        self.write(BB + 4, 0x19491001)
        self.write(0xe000ed00, 0x410fd213)
        self.cpu.hook_add(UC_HOOK_MEM_READ, self.read_radio, begin=BB, end=BB + 0x118)
        self.cpu.hook_add(UC_HOOK_MEM_WRITE, self.write_radio, begin=BB, end=BB + 0x118)
        self.cpu.hook_add(UC_HOOK_MEM_READ, self.systick, begin=SYST, end=SYST)
        self.cpu.hook_add(UC_HOOK_MEM_READ, self.clock, begin=DWT, end=DWT)
        status = self.symbols["fr29dp_central_status"]
        self.cpu.hook_add(UC_HOOK_MEM_WRITE, self.observe_status, begin=status, end=status)
        self.cpu.hook_add(UC_HOOK_CODE, self.track)
        for name, hook in (
            ("fr29dp_start_scheduler", self.task_entry),
            ("fr29dp_stack_remaining", self.heartbeat), ("vTaskDelay", self.skip_delay),
        ):
            address = self.symbols[name] & ~1
            self.cpu.hook_add(UC_HOOK_CODE, hook, begin=address, end=address)

        self.cpu.emu_start(self.symbols["Reset_Handler"] | 1, 0, timeout=15_000_000, count=5_000_000)
        phase = self.read(self.symbols["fr29dp_gatt_phase"])
        stamp = self.symbols["fr29dp_ble_service_timing"]
        timing = struct.unpack("<4I", self.cpu.mem_read(stamp, 16))
        painted = bytes(self.cpu.mem_read(self.stack_bottom, self.stack_size))
        watermark = len(painted) - len(painted.lstrip(b"\xa5"))
        live = self.lowest_psp - self.stack_bottom
        gatt_replay(self.statuses, phase, self.att_requests,
                    self.completed_tx, self.live_tx is not None,
                    self.cpu.mem_read(self.request, 20), timing, self.stack_size, watermark, live)
        print(f"GATT echo and disconnect verified; task stack free {min(watermark, live)} B "
              f"(watermark={watermark} B, live PSP={live} B)")

        if os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as out:
                print("### FR8029DP FreeRTOS GATT · simulated peer", file=out)
                print(gatt_summary(self.elf_digest, watermark, live, timing), file=out)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
                print("gatt_stack=passed", file=out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path, help="linked FreeRTOS GATT Client and timing ELF")
    ClientStackCheck(parser.parse_args().elf).run()
