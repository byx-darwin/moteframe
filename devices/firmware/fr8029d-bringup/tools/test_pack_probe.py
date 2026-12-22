"""Offline tests for the FR8029D probe package and its restoration plan."""
from hashlib import sha256
import struct
import unittest
import zlib

from pack_probe import build_package, validate_image
from pack_boot_v2 import SLOT_A, SLOT_B, build_image, full_slot_fixture, linked_payload


def make_stock():
    size = 0x100000
    flash = bytearray(b"\xff" * size)
    flash[0x1000:0x2000] = bytes(4096)
    app = struct.pack("<II", 0x2000B058, 0x10002121) + b"\x31" * 5000
    flash[0x2000:0x2000 + len(app)] = app
    struct.pack_into("<9I", flash, 0, 0xFFFFFFFF, 0, len(app), 0x2000, 0x4000, 0x20,
                     zlib.crc32(app), 0x51525251, 0x00D02E83)
    struct.pack_into("<3I", flash, 36, zlib.crc32(flash[:36]), 0x51525251, 0x8020)
    # Preserve unrelated device-specific state.
    flash[-1] = 0x41
    return bytes(flash)


def make_elf(base=0x10002000):
    payload = bytearray(628)
    reset = base + 0x141
    struct.pack_into("<II", payload, 0, 0x20008000, reset)
    struct.pack_into("<H", payload, 320, 0xB672)
    elf = bytearray(512) + payload
    struct.pack_into("<16sHHIIIIIHHHHHH", elf, 0, b"\x7fELF\x01\x01\x01",
                     2, 40, 1, reset, 52, 0, 0, 52, 32, 1, 0, 0, 0)
    struct.pack_into("<8I", elf, 52, 1, 512, base, base, len(payload),
                     len(payload), 5, 512)
    return bytes(elf)


class BootV2PackageTests(unittest.TestCase):
    def test_full_fixture_preserves_a_and_excludes_b(self):
        source = make_elf(0x10006000)
        full = full_slot_fixture(source, SLOT_A)
        self.assertEqual(full, full_slot_fixture(source, SLOT_A))
        raw = linked_payload(full, SLOT_A)
        self.assertEqual(len(raw), 216 * 1024)
        self.assertTrue(raw.startswith(linked_payload(source, SLOT_A)))
        self.assertNotEqual(raw[-256:], b"\xff" * 256)
        with self.assertRaises(ValueError):
            full_slot_fixture(make_elf(0x10042000), SLOT_A)

    def test_full_b_fixture_pins_b_vector_and_rejects_a(self):
        image = make_elf(0x10042000)
        full = full_slot_fixture(image, SLOT_B)
        raw = linked_payload(full, SLOT_B)
        self.assertEqual(len(raw), 216 * 1024)
        self.assertTrue(raw.startswith(linked_payload(image, SLOT_B)))
        self.assertEqual(full, full_slot_fixture(image, SLOT_B))
        with self.assertRaises(ValueError):
            full_slot_fixture(make_elf(0x10006000), SLOT_B)

    def test_packages_confirmed_and_trial_images_without_touching_retained_regions(self):
        backup = bytearray(make_stock())
        for sector in range(0x3C000, 0x42000, 4096):
            backup[sector] = 0x34
        supervisor = make_elf()
        slot_a = make_elf(0x10006000)
        slot_b = make_elf(0x10042000)
        overlay = build_image(backup, supervisor, slot_a, slot_b)
        for base, image in [(0x2000, supervisor), (0x6000, slot_a), (0x42000, slot_b)]:
            self.assertEqual(overlay[base:base + 628], image[512:])
        self.assertEqual(overlay[0x1000:0x2000], backup[0x1000:0x2000])
        self.assertEqual(overlay[0x3C000:0x42000], backup[0x3C000:0x42000])
        self.assertEqual(overlay[0x7E000:], backup[0x7E000:])
        for address, header in [(0x7C000, b"\x01\x00\x00\x00MFB2\x01\x00\x00\x00"),
                                (0x7D000, b"\x02\x00\x00\x00MFB2\x01\x02\x01\x00")]:
            body = overlay[address:address + 84]
            crc = struct.pack("<I", zlib.crc32(body))
            self.assertEqual(body[:12], header)
            self.assertEqual(body[16:48], sha256(slot_a[512:]).digest())
            self.assertEqual(overlay[address + 84:address + 88], crc)
            self.assertEqual(overlay[address + 256:address + 264], crc + b"MFJC")
        self.assertEqual(overlay[0x7D000 + 52:0x7D000 + 84], sha256(slot_b[512:]).digest())

    def test_refuses_an_application_linked_for_the_other_slot(self):
        slot_a = make_elf(0x10006000)
        with self.assertRaisesRegex(ValueError, "partition"):
            build_image(make_stock(), make_elf(), slot_a, slot_a)


class PackageTests(unittest.TestCase):
    def test_packages_two_sectors_and_restores_full_original(self):
        stock = make_stock()
        candidate, patches = build_package(stock, make_elf())
        self.assertEqual([patch.offset for patch in patches], [0x2000, 0])
        self.assertEqual(candidate[0x1000:0x2000], stock[0x1000:0x2000])
        self.assertEqual(candidate[0x3000:], stock[0x3000:])
        self.assertEqual(candidate[0x2000:0x2000 + 628], make_elf()[512:])
        self.assertEqual(candidate[0x2000 + 628:0x3000], b"\xff" * (4096 - 628))
        self.assertEqual(validate_image(candidate)["payload_bytes"], 628)
        self.assertEqual(struct.unpack_from("<I", candidate, 24)[0], zlib.crc32(make_elf()[512:]))
        self.assertEqual(struct.unpack_from("<I", candidate, 36)[0], zlib.crc32(candidate[:36]))
        restored = bytearray(candidate)
        for patch in patches:
            self.assertEqual(len(patch.original), 4096)
            self.assertEqual(candidate[patch.offset:patch.offset + 4096], patch.replacement)
            restored[patch.offset:patch.offset + 4096] = patch.original
        self.assertEqual(restored, stock)

    def test_header_binds_same_probe_to_full_backup(self):
        first = make_stock()
        second = first[:-1] + bytes([first[-1] ^ 1])
        for backup in (first, second):
            image, _ = build_package(backup, make_elf())
            self.assertEqual(image[220:256], b"MF01" + sha256(backup).digest())
        occupied = bytearray(first)
        occupied[220] = 0
        with self.assertRaisesRegex(ValueError, "marker"):
            build_package(occupied, make_elf())

    def test_rejects_corrupt_header_or_stock_payload(self):
        for offset in (36, 0x2020):
            with self.subTest(offset=offset):
                damaged = bytearray(make_stock())
                damaged[offset] ^= 1
                with self.assertRaisesRegex(ValueError, "CRC"):
                    build_package(bytes(damaged), make_elf())

    def test_rejects_non_empty_ota_sector_and_incompatible_header(self):
        for offset, message in ((0x1000, "OTA"), (44, "boot policy")):
            with self.subTest(offset=offset):
                damaged = bytearray(make_stock())
                damaged[offset] ^= 1
                with self.assertRaisesRegex(ValueError, message):
                    build_package(bytes(damaged), make_elf())

    def test_rejects_wrong_load_address_truncated_segment_or_invalid_vectors(self):
        for offset, word, message in (
            (64, 0x20003000, "XIP"),
            (56, 0xFFFFF000, "segment"),
            (512, 0x20007000, "stack"),
            (516, 0x10002140, "Thumb"),
            (24, 0x10002143, "entry"),
        ):
            with self.subTest(offset=offset):
                broken = bytearray(make_elf())
                struct.pack_into("<I", broken, offset, word)
                with self.assertRaisesRegex(ValueError, message):
                    build_package(make_stock(), bytes(broken))

    def test_includes_contiguous_flash_backed_ram_initializers(self):
        elf = bytearray(make_elf())
        initializer = bytes.fromhex("00207047")
        struct.pack_into("<H", elf, 44, 2)
        struct.pack_into("<8I", elf, 84, 1, len(elf), 0x20003000,
                         0x10002000 + 628, len(initializer), len(initializer), 6, 4)
        elf.extend(initializer)
        candidate, _ = build_package(make_stock(), bytes(elf))
        self.assertEqual(validate_image(candidate)["payload_bytes"], 632)
        self.assertEqual(candidate[0x2000 + 628:0x2000 + 632], initializer)

    def test_rejects_extra_ram_load(self):
        broken = bytearray(make_elf())
        struct.pack_into("<H", broken, 44, 2)
        struct.pack_into("<8I", broken, 84, 1, 0, 0x20003000, 0x20003000, 0, 4, 6, 4)
        with self.assertRaisesRegex(ValueError, "one load"):
            build_package(make_stock(), bytes(broken))
