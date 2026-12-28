"""Cortex-M image identity for the reviewed offline toolchains."""

import struct

# AAPCS32 M profile + soft-float EABI5. Ambiguous attributes require manual review.
PLATFORMS = {
    "mh1902t": ("thumbv7m-none-eabi", 10),
    **{chip: ("thumbv8m.main-none-eabi", 17) for chip in ("fr8026d", "fr8029d", "fr8029dp")},
}


ELF_HEADER = struct.Struct("<16sHHIIIIIHHHHHH")
# Optional attributes as emitted by the pinned linkers. Unknown values require review.
REVIEWED = {14: 0, 17: 1, 18: 4, 20: 1, 21: 1, 23: 3, 24: 1, 25: 1, 30: 3,
            34: 1, 38: 1, 67: b"2.09"}


def arm_header(data):
    if len(data) < ELF_HEADER.size:
        raise ValueError("truncated ARM ELF")
    header = ELF_HEADER.unpack_from(data)
    if (header[0][:7] != b"\x7fELF\x01\x01\x01" or header[1:4] != (2, 40, 1)
            or header[8] != ELF_HEADER.size or header[7] != 0x05000200):
        raise ValueError("expected ARM ELF32 soft-float executable")
    return header


def arm_contract(chip, target, arch, profile, flags, vfp):
    if (PLATFORMS.get(chip) != (target, arch) or profile != ord("M")
            or flags != 0x05000200 or vfp != 0):
        raise ValueError("unverified chip, Cortex-M architecture or float ABI; manual review required")


def arm_attributes(data, chip, flags, target=None):
    """Strict subset emitted by the reviewed Cortex-M linkers, one AEABI file record.

    Accept only known string tags and single-byte integer attributes. Reject
    new encodings for review instead of guessing how many bytes to skip.
    """
    if (len(data) < 16 or data[0] != ord("A") or data[5:12] != b"aeabi\0\x01"
            or int.from_bytes(data[1:5], "little") != len(data)-1
            or int.from_bytes(data[12:16], "little") != len(data)-11):
        raise ValueError("expected a single ARM file attributes record")
    fields = {}
    offset = 16
    while offset < len(data):
        tag = data[offset]
        offset += 1
        if tag in fields or offset == len(data):
            raise ValueError("duplicate or truncated ARM attribute")
        if tag in (5, 67):  # CPU name and conformance
            end = data.index(0, offset)
            fields[tag] = data[offset:end]
            offset = end + 1
        elif (tag in (6, 7, 8, 9, 28) or tag in REVIEWED) and data[offset] < 128:
            fields[tag] = data[offset]
            offset += 1
        else:
            raise ValueError("unreviewed ARM attribute encoding")
    if any(fields[tag] != REVIEWED[tag] for tag in fields.keys() & REVIEWED.keys()):
        raise ValueError("unreviewed ARM attribute value")
    if chip not in PLATFORMS:
        raise ValueError("unverified chip")
    expected = PLATFORMS[chip][0] if target is None else target
    arm_contract(chip, expected, fields.get(6), fields.get(7), flags, fields.get(28, 0))
    cpu, thumb = (b"cortex-m3", 2) if chip == "mh1902t" else (b"cortex-m33", 3)
    if fields.get(8) != 0 or fields.get(9) != thumb:
        raise ValueError("missing or unexpected ARM or Thumb ISA use")
    if fields.get(5, cpu) != cpu:
        raise ValueError("unexpected reference CPU")


def check_elf(elf, chip, target=None):
    """Check the same AEABI record for radio, service and downstream ELF readers."""
    position = elf.stream.tell()
    try:
        elf.stream.seek(0)
        header = arm_header(elf.stream.read(ELF_HEADER.size))
    finally:
        elf.stream.seek(position)
    attrs = [s for s in elf.iter_sections()
             if s.name == ".ARM.attributes" or s["sh_type"] == "SHT_ARM_ATTRIBUTES"]
    if (len(attrs) != 1 or attrs[0].name != ".ARM.attributes"
            or attrs[0]["sh_type"] != "SHT_ARM_ATTRIBUTES" or attrs[0]["sh_flags"]):
        raise ValueError("missing or ambiguous ARM attributes section")
    data = attrs[0].data()
    if len(data) != attrs[0]["sh_size"]:
        raise ValueError("truncated ARM attributes")
    arm_attributes(data, chip, header[7], target)
