"""Synthetic text-layer fragments, no vendor material or connected board required."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "devices/scripts"))
import hardware_review as hw


class Extract(unittest.TestCase):
    def test_header_and_mcu_same_row_are_separate(self):
        page = [(66, 189, "PA6"), (74, 189, "7"), (86, 189, "8"), (92, 189, "PA7"),
                (138, 189, "PA0"), (145, 188.5, "3"), (364, 188.5, "2")]
        self.assertEqual(hw.board_pins(page), {"PA0": 3})
        self.assertEqual(hw.connector(page, 65, 181, 211), {7: "PA6", 8: "PA7"})

    def test_ambiguous_pin_is_not_guessed(self):
        with self.assertRaises(ValueError):
            hw.board_pins([(138, 190, "PA0"), (145, 190, "3"), (145, 190, "4")])

    def test_rotated_labels_and_shared_pad(self):
        page = [(487, 438, "PC2&PP4"), (486, 412, "31"), (472, 412, "30"),
                (566, 230, "MIC_INN"), (537, 230, "47")]
        self.assertEqual(hw.bonded(page), {"PC2": 31, "MIC_INN": 47})

    def test_blank_mux_cells_are_not_collapsed(self):
        page = [(94, 120, "GPIO_A0"), (222, 121, "I2C0_SCK"),
                (477, 120, "USB_DP"), (94, 140, "GPIO_A1"), (222, 141, "I2C0_SDA")]
        rows = hw.mux(page, 609)
        self.assertEqual(rows["PA0"]["functions"]["USB_DP"], "6")
        self.assertEqual(rows["PA0"]["functions"]["I2C0_SCK"], "2")
        self.assertNotIn("I2C0_SDA", rows["PA0"]["functions"])

    def test_wrong_input_or_ambiguous_zip_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "unknown"
            path.write_bytes(b"not this edition")
            with self.assertRaises(ValueError):
                hw.source(path, "header")
            with zipfile.ZipFile(path, "w") as z:
                for folder in ("a", "b"):
                    z.writestr(folder + "/fr802x.h", b"bad")
            with self.assertRaisesRegex(ValueError, "ambiguous"):
                hw.source(path, "header")


class Compare(unittest.TestCase):
    def setUp(self):
        self.board = {"pins": {"PA0": 3, "PA1": 4},
                      "nets": {"J7.1": "PA0", "J7.2": "PA1"},
                      "jumpers": {"OTG-DP": {"pad": "PA0", "pair": [7, 8]},
                                  "OTG-DM": {"pad": "PA1", "pair": [9, 10]}}, "paths": {}}
        self.chip = {"pins": self.board["pins"].copy(),
                     "mux": {"PA0": {"page": 1, "functions": {"I2C0_SCK": "2", "USB_DP": "6"}},
                             "PA1": {"page": 1, "functions": {"I2C0_SDA": "2", "USB_DM": "6"}}}}
        self.routes = {"bus": [("J7.1", "PA0", "I2C0_SCK", "2"), ("J7.2", "PA1", "I2C0_SDA", "2")],
                       "usb": [("OTG-DP", "PA0", "USB_DP", "6"), ("OTG-DM", "PA1", "USB_DM", "6")]}

    def check(self, *uses):
        return hw.compare(self.board, self.chip, {key: self.routes[key] for key in uses})

    def test_alternatives_do_not_conflict_until_selected(self):
        self.assertFalse(self.check("bus")["conflicts"])
        both = self.check("bus", "usb")
        self.assertEqual(len(both["conflicts"]), 2)
        self.assertIn("PA1", str(both["conflicts"]))

    def test_wrong_bond_mux_or_connector_blocks(self):
        self.chip["pins"]["PA0"] = 8
        self.chip["mux"]["PA1"]["functions"]["I2C0_SDA"] = "1"
        self.board["nets"]["J7.2"] = "PA0"
        self.assertEqual(len(self.check("bus")["conflicts"]), 3)

    def test_family_only_row_is_not_a_bond(self):
        del self.chip["pins"]["PA1"]
        self.assertTrue(self.check("bus")["conflicts"])

    def test_board_label_is_not_a_touch_channel(self):
        self.board["pins"]["PC2"] = self.chip["pins"]["PC2"] = 31
        self.board["paths"]["TK2"] = {"pad": "PC2", "via": "R56"}
        self.chip["mux"]["PC2"] = {"page": 1, "functions": {"TK4": "analog"}}
        self.routes["touch"] = [("TK2", "PC2", "TK4", "analog")]
        self.assertFalse(self.check("touch")["conflicts"])
        self.chip["mux"]["PC2"]["functions"] = {"TK2": "analog"}
        self.assertTrue(self.check("touch")["conflicts"])

    def test_conflicting_addresses_never_silently_resolve(self):
        self.assertEqual(hw.address_status([1, 2], 3, 3), "review")
        self.assertEqual(hw.address_status([3, 3], 3, 4), "conflict")
        self.assertEqual(hw.address_status([3, 3], 3, 3), "match")

    def test_edited_intermediate_is_rejected(self):
        data = hw.envelope("board", self.board)
        data["facts"]["nets"]["J7.1"] = "PA1"
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            hw.unpack(data, "board")

    def test_wrong_stage_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "stage"):
            hw.unpack(hw.envelope("board", self.board), "chip")


class Selection(unittest.TestCase):
    def test_split_dp_suffix_not_used_as_d(self):
        page = [(62, 200, "FR8029D"), (78, 211, "P"), (274, 205, "2"),
                (62, 150, "FR8029D"), (186, 150, "144"), (218, 150, "8"),
                (244, 150, "96"), (275, 150, "-"), (299, 150, "42"),
                (900, 145, "QFN6"), (901, 155, "8")]
        part = hw.selection(page)
        self.assertEqual(part["package"], "QFN68")
        self.assertEqual(part["psram_mb"], None)
        self.assertEqual(part["flash_mbit"], 8)
        with self.assertRaises(ValueError):
            hw.selection(page[:3])

    def test_real_board_routes_and_driver_are_read(self):
        routes, base = hw.firmware_routes(hw.ROLES)
        self.assertEqual(base, 0x50030000)
        self.assertEqual(routes["touch"][1], ("TK6", "PC3", "TK5", "analog"))
        self.assertEqual(routes["i2c0"][0], ("J7.1", "PA0", "I2C0_SCK", "2"))
        self.assertEqual(routes["buzzer"][0], ("Buzzer", "PA4", "PWM_4", "5"))


class Integrity(unittest.TestCase):
    def test_missing_coverage_cannot_be_resealed_as_complete(self):
        with self.assertRaises(ValueError):
            hw.unpack(hw.envelope("board", {"pins": {}}), "board")

    def test_duplicate_key_is_invalid(self):
        with self.assertRaises(ValueError):
            hw.unique_pairs([("PA0", 3), ("PA0", 4)])

    def test_stale_profile_is_invalid(self):
        data = hw.envelope("chip", {})
        data["profile"] = "different board"
        with self.assertRaisesRegex(ValueError, "edition"):
            hw.unpack(data, "chip")

    def test_cli_outcomes_without_vendor_files(self):
        pins = {f"P{p}{n}": i + 1 for i, (p, n) in enumerate(
            (p, n) for p in "ABC" for n in range(16) if p != "B" or n not in range(8, 14))}
        pins.update(MIC_INP=46, MIC_INN=47, MIC_BIAS=48)
        nets = {f"J7.{i}": p for p, i in pins.items() if p not in hw.MIC}
        nets.update(SWCLK="PB6", SWDIO="PB7", Debug_RX="PC10", Debug_TX="PC11")
        paths = {"D7": {"pad": "PA5"}, "MIC+": {"pad": "MIC_INP"}, "MIC-": {"pad": "MIC_INN"},
                 "TK2": {"pad": "PC2"}, "TK6": {"pad": "PC3"}}
        jumpers = {str(i): {"pad": "PC0"} for i in range(5)}
        jumpers.update({"OTG-DP": {"pad": "PA0", "pair": [7, 8]},
                        "OTG-DM": {"pad": "PA1", "pair": [9, 10]}})
        board = dict(pins=pins, nets=nets, paths=paths, jumpers=jumpers, evidence="synthetic")
        mux = {f"P{p}{n}": {} for p in "ABC" for n in range(16)}
        mux.update(PA0={"functions": {"I2C0_SCK": "2", "USB_DP": "6"}},
                   PA1={"functions": {"I2C0_SDA": "2", "USB_DM": "6"}},
                   PA5={"functions": {"GPIO_A5": "0"}})
        part = dict(pins=pins, device=dict(model="FR8029D", package="QFN68"), package_page=1,
                    unbonded=[], mux=mux, i2c0=dict(manual_bases={"a": "0x1", "b": "0x2"},
                                                   sdk_base="0x50030000", sdk_irq=30, manual_irq_p48=30))
        with tempfile.TemporaryDirectory() as tmp:
            a, b = Path(tmp) / "board.json", Path(tmp) / "chip.json"
            a.write_text(json.dumps(hw.envelope("board", board)))
            b.write_text(json.dumps(hw.envelope("chip", part)))
            cmd = [sys.executable, "-B", hw.__file__, "check", a, b, "--use"]
            for roles, code, status in [(["led"], 0, "match"), (["i2c0"], 3, "review"),
                                        (["usb", "i2c0"], 1, "conflict")]:
                run = subprocess.run(cmd + roles, capture_output=True)
                self.assertEqual(run.returncode, code, run.stderr)
                self.assertEqual(json.loads(run.stdout)["status"], status)
            a.write_text(a.read_text().replace('"pad": "PA5"', '"pad": "PA6"'))
            run = subprocess.run(cmd + ["led"], capture_output=True)
            self.assertEqual(run.returncode, 2)
            self.assertFalse(run.stdout)
            self.assertIn(b"checksum mismatch", run.stderr)
