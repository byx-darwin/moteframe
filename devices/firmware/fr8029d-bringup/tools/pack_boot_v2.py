#!/usr/bin/env python3
"""Generate an offline FR8029D layout-v2 image from a verified v1 backup."""
import argparse
from hashlib import sha256
from pathlib import Path
import struct
import sys
from zlib import crc32

from gatt_notify_memory import ELF_HEADER, PROGRAM, elf_rows
from pack_probe import APP_ADDRESS, APP_OFFSET, FLASH_BASE, SECTOR_BYTES, validate_image

SUPERVISOR_END = 0x6000
SLOT_A = (SUPERVISOR_END, 0x3C000)
SLOT_B = (0x42000, 0x78000)
JOURNAL_A = 0x7C000
JOURNAL_B = 0x7D000


def linked_payload(blob, bank):
    """Extract contiguous Flash load bytes at one exact linked address."""
    if len(blob) < ELF_HEADER.size:
        raise ValueError("Truncated ELF")
    header = ELF_HEADER.unpack_from(blob)
    if (header[0][:7] != b"\x7fELF\x01\x01\x01"
            or header[1:4] != (2, 40, 1) or header[8] != ELF_HEADER.size):
        raise ValueError("Expected a little-endian ELF32 ARM executable")
    start, end = (FLASH_BASE + offset for offset in bank)
    programs = elf_rows(blob, header[5], header[9], header[10], PROGRAM)
    loads = [row for row in programs if row[0] == 1 and row[4]]
    if not 1 <= len(loads) <= 2:
        raise ValueError("Expected one code load and at most one SRAM initializer")
    payload = bytearray()
    for index, (_, offset, virtual, physical, size, memory, flags, _) in enumerate(loads):
        if (physical != start + len(payload) or physical + size > end
                or not size <= memory or size % 4 or offset + size > len(blob)):
            raise ValueError("Load segment is outside its assigned Flash partition")
        if index == 0:
            if (virtual, flags) != (start, 5) or size < 322 or size != memory:
                raise ValueError("The program is linked for a different bank")
            msp, reset = struct.unpack_from("<II", blob, offset)
            if msp % 8 or not 0x20003000 < msp <= 0x20018000:
                raise ValueError("Invalid initial stack")
            if (reset != header[4] or not reset & 1
                    or not start + 320 <= reset - 1 <= start + size - 2):
                raise ValueError("Invalid reset vector for this bank")
        elif flags != 6 or not 0x20003000 <= virtual < virtual + memory <= 0x20018000:
            raise ValueError("Invalid SRAM initializer")
        payload.extend(blob[offset:offset + size])
    return bytes(payload)


def record(generation, confirmed, trial=None):
    """Encode the Rust layout-v2 journal wire format."""
    body = struct.pack("<I4sBBBBI", generation, b"MFB2", 1, 2 if trial else 0,
                       1 if trial else 0, 0, len(confirmed)) + sha256(confirmed).digest()
    body += struct.pack("<I", len(trial)) + sha256(trial).digest() if trial else bytes(36)
    checksum = struct.pack("<I", crc32(body))
    assert len(body) == 84
    return (body + checksum).ljust(256, b"\xff") + checksum + b"MFJC"


def build_image(stock, supervisor_elf, confirmed_elf, trial_elf=None):
    """Return an overlay that deliberately leaves FlashEnv and config slots intact."""
    validate_image(stock)
    if stock[SECTOR_BYTES:APP_OFFSET] != bytes(SECTOR_BYTES):
        raise ValueError("Start from the validated backup with an empty ROM OTA sector")
    supervisor = linked_payload(supervisor_elf, (APP_OFFSET, SUPERVISOR_END))
    confirmed = linked_payload(confirmed_elf, SLOT_A)
    trial = linked_payload(trial_elf, SLOT_B) if trial_elf is not None else None
    overlay = bytearray(stock)
    for bounds, payload in [((APP_OFFSET, SUPERVISOR_END), supervisor), (SLOT_A, confirmed),
                            (SLOT_B, trial), ((JOURNAL_A, JOURNAL_B), record(1, confirmed)),
                            ((JOURNAL_B, JOURNAL_B + SECTOR_BYTES),
                             record(2, confirmed, trial) if trial else b"")]:
        if payload is not None:
            start, end = bounds
            overlay[start:end] = payload.ljust(end - start, b"\xff")
    struct.pack_into("<I", overlay, 8, len(supervisor))
    struct.pack_into("<I", overlay, 24, crc32(supervisor))
    struct.pack_into("<I", overlay, 36, crc32(overlay[:36]))
    validate_image(overlay)
    assert overlay[0x3C000:0x42000] == stock[0x3C000:0x42000]
    return bytes(overlay)


def main():
    if sys.argv[1:2] == ["ota-payload"]:
        parser = argparse.ArgumentParser(description="Extract raw OTA bytes for one linked v2 slot.")
        parser.add_argument("slot", choices=("a", "b"))
        parser.add_argument("elf", type=Path)
        args = parser.parse_args(sys.argv[2:])
        slot = SLOT_A if args.slot == "a" else SLOT_B
        try:
            sys.stdout.buffer.write(linked_payload(args.elf.read_bytes(), slot))
        except (OSError, ValueError) as error:
            parser.exit(2, f"{error}\n")
        return

    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("backup", "supervisor", "confirmed", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--trial", type=Path, help="optional slot B trial ELF")
    args = parser.parse_args()
    try:
        image = build_image(args.backup.read_bytes(), args.supervisor.read_bytes(),
                            args.confirmed.read_bytes(),
                            args.trial.read_bytes() if args.trial else None)
        with args.output.open("xb") as output:
            output.write(image)
    except (OSError, ValueError) as error:
        parser.exit(2, f"{error}\n")
    print(f"{args.output} SHA-256 {sha256(image).hexdigest()}")


if __name__ == "__main__":
    main()
