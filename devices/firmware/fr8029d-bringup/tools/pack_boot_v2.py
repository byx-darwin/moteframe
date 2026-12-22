#!/usr/bin/env python3
"""Generate an offline FR8029D layout-v2 image from a verified v1 backup."""
import argparse
from hashlib import sha256, shake_256
from pathlib import Path
import struct
import sys
from zlib import crc32

from gatt_notify_memory import ELF_HEADER, PROGRAM, elf_rows, elf_sections_and_symbols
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


def full_slot_fixture(elf, bank):
    """Test-only ELF for pinning 216 KiB. Preserve the symbol ELF separately."""
    payload = linked_payload(elf, bank)
    length = bank[1] - bank[0]
    # Preserve every loaded byte, including the SRAM initializer, then fill
    # unused Flash deterministically. Never treat this wrapper as a debug ELF.
    padded = payload + shake_256(payload).digest(length - len(payload))
    start = FLASH_BASE + bank[0]
    header = list(ELF_HEADER.unpack_from(elf))
    header[5:7] = [ELF_HEADER.size, 0]
    header[9:] = [PROGRAM.size, 1, 0, 0, 0]
    load = PROGRAM.pack(1, ELF_HEADER.size + PROGRAM.size, start, start, length, length, 5, 4)
    return ELF_HEADER.pack(*header) + load + padded


def release_manifest(blob, compatibility_class, sequence):
    """Derive the canonical signing body from one linked A/B OTA image."""
    if len(compatibility_class) != 16 or compatibility_class in (bytes(16), b"\xff" * 16):
        raise ValueError("Hardware class must be a non-reserved 16-byte value")
    if not 0 < sequence <= 0xFFFFFFFF:
        raise ValueError("Release sequence must be between 1 and 4294967295")
    if len(blob) < ELF_HEADER.size:
        raise ValueError("Truncated ELF")
    header = ELF_HEADER.unpack_from(blob)
    if (header[0][:7] != b"\x7fELF\x01\x01\x01"
            or header[1:4] != (2, 40, 1) or header[8] != ELF_HEADER.size):
        raise ValueError("Expected a little-endian ELF32 ARM executable")
    _, _, symbols = elf_sections_and_symbols(blob, header)
    if "__gatt_signed_release" in symbols:
        built_sequence = symbols.get("__gatt_release_sequence", (0,))[0]
        built_class = b"".join(
            struct.pack("<I", symbols.get(f"__gatt_release_class_{word}", (0,))[0])
            for word in range(4)
        )
        if (sequence, compatibility_class) != (built_sequence, built_class):
            raise ValueError("Release class and sequence must match the linked image")
    origin = symbols.get("__boot_slot_start", (0,))[0]
    end = symbols.get("__boot_slot_end", (0,))[0]
    if "__gatt_ota_ab" not in symbols:
        raise ValueError("A release target must include the A/B OTA receiver")
    for target, bank in enumerate((SLOT_A, SLOT_B), start=1):
        if (origin, end) == (FLASH_BASE + bank[0], FLASH_BASE + bank[1]):
            break
    else:
        raise ValueError("Release ELF is missing its A/B slot boundaries")
    payload = linked_payload(blob, bank)
    runtime = 2 if "__gatt_freertos" in symbols else 1
    role = 2 if "__gatt_dual_role" in symbols else 1
    return struct.pack(
        "<4s16sHBBB3xIII32s", b"MFU1", compatibility_class, 2, runtime, role, target,
        sequence, len(payload), crc32(payload), sha256(payload).digest(),
    )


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
    if sys.argv[1:2] in (["bench-full-a"], ["bench-full-b"]):
        bank = SLOT_A if sys.argv[1] == "bench-full-a" else SLOT_B
        parser = argparse.ArgumentParser(description="Prepare a pinned full-slot test fixture only.")
        parser.add_argument("elf", type=Path)
        parser.add_argument("output", type=Path)
        args = parser.parse_args(sys.argv[2:])
        try:
            fixture = full_slot_fixture(args.elf.read_bytes(), bank)
            with args.output.open("xb") as output:
                output.write(fixture)
        except (OSError, ValueError) as error:
            parser.exit(2, f"{error}\n")
        return

    if sys.argv[1:2] == ["release-manifest"]:
        parser = argparse.ArgumentParser(description="Emit the signing body for a linked A/B OTA image.")
        parser.add_argument("elf", type=Path)
        parser.add_argument("class_id", help="16-byte hardware class as 32 hexadecimal digits")
        parser.add_argument("sequence", type=int)
        args = parser.parse_args(sys.argv[2:])
        try:
            if len(args.class_id) != 32:
                raise ValueError("Expected 32 hexadecimal digits for the hardware class")
            body = release_manifest(args.elf.read_bytes(), bytes.fromhex(args.class_id), args.sequence)
            sys.stdout.buffer.write(body)
        except (OSError, ValueError) as error:
            parser.exit(2, f"{error}\n")
        return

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
