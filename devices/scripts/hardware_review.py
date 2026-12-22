"""Offline S1/S3/S4 review. The PDF coordinate adapter is specific to these editions."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
from xml.etree import ElementTree
import zipfile

DEVICES = Path(__file__).resolve().parents[1]
PROFILE = "FR8029D DEV0.2 / QFN68"
# Only feed the calibrated text layers to Poppler. Different editions need review.
SOURCES = {
    "board": ("FR8029D_DEV0.2开发板使用说明_20260108.pdf",
              "462a87d4e7462302460fd4d681d23de3362f0bf2e6065351b1bf28573f44f9c3"),
    "package": ("FR8029D_FR8029DP_QFN68_RD_V1.2.pdf",
                "f5b73b44f6246b62bdadc62bd041294595177fbf094dcff4999b2b296780445c"),
    "manual": ("FR802x_FR803x 参考手册V1.5.pdf",
               "afd271fcc252de9d08008fd94845926a9a905136d3548137e38fceefbc261b61"),
    "selection": ("富芮坤FR802X简介-2025-12.pdf",
                  "8a85305d8e9475592b626873db7ea967cb3e8e8e6b5e4e119bbf835931bb6f59"),
    "header": ("fr802x.h", "5b49dcd7880493859112e7e9eb00c1b000bcb3a4ae2014f15c1c7d6bd37c18fc"),
}
PAD = r"P[ABC]\d+"
MIC = {"MIC_INP", "MIC_INN", "MIC_BIAS"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def one(values, label):
    items = list(values)
    require(len(items) == 1, f"missing or ambiguous {label}")
    return items[0]


def source(path, key):
    name, digest = SOURCES[key]
    limit = 32 * 1024 * 1024
    if zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as archive:
            entry = one((i for i in archive.infolist() if Path(i.filename).name == name), key)
            require(entry.file_size <= limit, "oversized member")
            data = archive.read(entry)
    else:
        require(path.stat().st_size <= limit, "oversized input")
        data = path.read_bytes()
    require(hashlib.sha256(data).hexdigest() == digest, f"unreviewed {key} edition")
    return data


def page(data, number, layout=False):
    result = subprocess.run(["pdftotext", "-f", str(number), "-l", str(number),
                             "-layout" if layout else "-bbox", "-", "-"],
                            input=data, capture_output=True, timeout=30, check=True)
    if layout:
        return result.stdout.decode("utf-8")
    return [(float(w.get("xMin")), float(w.get("yMin")), w.text)
            for w in ElementTree.fromstring(result.stdout).iter() if w.tag.endswith("}word")]


def cell(words, left, right, y, pattern, tolerance=1):
    return one((v for x, h, v in words if left <= x < right and abs(y-h) <= tolerance
                and re.fullmatch(pattern, v)), f"{pattern} at ({left}, {y:.1f})")


def put(mapping, key, value):
    require(key not in mapping, f"duplicate {key}")
    mapping[key] = value


def board_pins(words):
    pins = {}
    for x, y, name in words:
        if 137 <= x <= 139 and re.fullmatch(PAD, name):
            put(pins, name, int(cell(words, 144, 147, y, r"\d+")))
        if 367 <= x <= 369 and name in MIC:
            put(pins, name, int(cell(words, 363, 366, y, r"\d+")))
    return pins


def connector(words, left, top, bottom):
    result = {}
    for x, y, name in words:
        if left <= x < left+3 and top <= y <= bottom and re.fullmatch(PAD, name):
            for start, end, pad in [(6, 11, name), (19, 23, cell(words, left+26, left+30, y, PAD))]:
                put(result, int(cell(words, left+start, left+end, y, r"\d+")), pad)
    return result


def schematic(board):
    words = page(board, 7)
    pins = board_pins(words)
    require(len(pins) == len(set(pins.values())) == 45 and MIC <= pins.keys(), "U7 coverage")
    nets = {}
    for name, top, bottom, count in [("J7", 181, 211, 24), ("J8", 238, 260, 18)]:
        header = connector(words, 65, top, bottom)
        require(set(header) == set(range(1, count+1)), name + " coverage")
        for num, pad in header.items():
            nets[f"{name}.{num}"] = pad
    require(set(nets.values()) == pins.keys()-MIC, "header coverage")
    jumpers = {}
    for x, y, pad in words:
        if 60 < x < 63 and 598 < y < 616 and re.fullmatch(PAD, pad):
            a = int(cell(words, 67, 70, y, r"\d+"))
            b = int(cell(words, 80, 83, y, r"\d+"))
            require(a % 2 and b == a + 1, "invalid J2 pair")
            label = cell(words, 84, 87, y, r"[\w-]+")
            put(jumpers, label, {"pair": [a, b], "pad": pad})
    require(len(jumpers) == 7, "J2 coverage")
    paths = {}
    # Keep electrode reference designators distinct from MCU touch channel numbers.
    for y, left, right, component, endpoint in [
            (343.8, 68, 89, "R52", "D7"), (366.9, 205, 241, "R56", "TK2"),
            (372.1, 205, 241, "R58", "TK6"), (402.9, 66, 104, "C45", r"MIC\+"),
            (405.4, 66, 104, "C46", "MIC-")]:
        pad = cell(words, left, left+3, y, PAD + "|MIC_INP|MIC_INN")
        label = cell(words, right, right+3, y, endpoint)
        paths[label] = {"pad": pad, "via": cell(words, left+4, right, y, component)}
    for x, y, label in words:
        if 124 < x < 127 and label in {"SWCLK", "SWDIO", "Debug_RX", "Debug_TX"}:
            put(nets, label, cell(words, 137, 139, y, PAD))
    require(len(nets) == 46, "missing SWD or debug route")
    return {"evidence": "board p7 U7, J7/J8 signal pins, J2, LED, touch, MIC1",
            "confidence": "text geometry only; inspect traces and shunts",
            "pins": pins, "nets": nets, "paths": paths, "jumpers": jumpers}


def bonded(words):
    pins = {}
    for x, y, value in words:
        pad = value.split("&")[0]
        if not re.fullmatch(PAD, pad) and pad not in MIC:
            continue
        if 250 < x < 260 or 565 < x < 570:
            left = 288 if x < 260 else 536
            number = cell(words, left, left+4, y, r"\d+")
        elif 435 < y < 440 or pad == "MIC_BIAS":
            number = cell(words, x-2, x+2, 412 if y > 400 else 162, r"\d+")
        else:
            continue
        put(pins, pad, int(number))
    return pins


def mux(words, number):
    rows = {}
    # Column starts in PDF points. Blank cells still occupy a full column.
    columns = {94: "0", 157: "1", 222: "2", 413: "5", 477: "6", 616: "8", 1052: "analog"}
    for x, y, label in words:
        if not (92 <= x <= 96 and re.fullmatch(r"GPIO_[ABC]\d+", label)):
            continue
        functions = {}
        for col, select in columns.items():
            for u, v, text in words:
                if abs(col-u) <= 3 and abs(y-v) < 4:
                    for fn in text.upper().split("/"):
                        if re.fullmatch(r"GPIO_[ABC]\d+|USART\d+_(?:RX|TX)|I2C\d+_(?:SCK|SDA)|"
                                        r"PWM_\d+|USB_D[PM]|CM33_SW(?:CK|D)|TK\d+", fn):
                            put(functions, fn, select)
        require(functions.get(label) == "0", "unaligned mux row")
        put(rows, "P"+label[5:], {"page": number, "functions": functions})
    return rows


def selection(words):
    # In the DP row the trailing P wraps onto a second line inside the part cell.
    rows = [y for x, y, text in words if text == "FR8029D" and 60 < x < 100
            and not any(60 < u < 100 and 0 < h-y < 15 and suffix == "P" for u, h, suffix in words)]
    y = one(rows, "exact FR8029D order code")
    package = cell(words, 898, 905, y-5, r"QFN\d") + cell(words, 898, 905, y+5, r"\d")
    ram = cell(words, 270, 280, y, r"-|\d+")
    return {"model": "FR8029D", "selection_page": 6, "package": package,
            "mhz": int(cell(words, 180, 192, y, r"\d+")),
            "flash_mbit": int(cell(words, 215, 224, y, r"\d+")),
            "ram_kb": int(cell(words, 240, 250, y, r"\d+")),
            "psram_mb": None if ram == "-" else int(ram),
            "gpio": int(cell(words, 295, 305, y, r"\d+"))}


def chip(manual, package, header, parts):
    device = selection(page(parts, 6))
    pins = bonded(page(package, 1))
    require(len(pins) == len(set(pins.values())) == 45 and MIC <= pins.keys(), "QFN68 coverage")
    require(device["gpio"] == len(pins)-len(MIC) and device["package"] == "QFN68", "selection mismatch")
    rows = {}
    for n in (609, 610):
        for pad, row in mux(page(manual, n), n).items():
            put(rows, pad, row)
    require(set(rows) == {f"P{port}{n}" for port in "ABC" for n in range(16)}, "mux coverage")
    require(pins.keys()-MIC <= rows.keys(), "missing pad functions")
    sdk = header.decode("utf-8", errors="replace")
    addresses = {}
    for number, pattern in [(46, r"(0x[\dA-Fa-f_]+)\s+I2C0\b"),
                            (166, r"I2C0\s*寄存器基地址[：:]\s*(0x[\dA-Fa-f_]+)")]:
        value = one(re.findall(pattern, page(manual, number, True)), "I2C0 address")
        addresses[f"manual p{number}"] = f"0x{int(value, 16):08X}"
    irq = one(re.findall(r"^\s*(\d+)\s+I2C0\b", page(manual, 48, True), re.M), "IRQ")
    return {"device": device, "pins": pins, "package_page": 1, "mux": rows,
            "unbonded": sorted(rows.keys()-pins.keys()),
            "i2c0": {"manual_bases": addresses, "manual_irq_p48": int(irq),
                     "sdk_base": one(re.findall(r"#define\s+I2C0_BASE\s+\((0x\w+)\)", sdk), "base"),
                     "sdk_irq": int(one(re.findall(r"\bI2C0_IRQn\s*=\s*(\d+)", sdk), "SDK IRQ"))}}


def envelope(kind, facts):
    keys = ["board"] if kind == "board" else ["manual", "package", "header", "selection"]
    sources = {k: SOURCES[k][1] for k in keys}
    data = {"version": 1, "kind": kind, "profile": PROFILE, "sources": sources, "facts": facts}
    data["sha256"] = hashlib.sha256(json.dumps(data, sort_keys=True).encode()).hexdigest()
    return data


def unique_pairs(pairs):
    result = {}
    for k, v in pairs:
        put(result, k, v)
    return result


def unpack(data, kind):
    require(data == envelope(kind, data["facts"]), f"{kind} stage, edition or checksum mismatch")
    facts = data["facts"]
    pins = facts["pins"]
    require(len(pins) == len(set(pins.values())) == 45 and MIC <= pins.keys()
            and all(type(n) is int and 1 <= n <= 68 for n in pins.values()), "pin coverage")
    if kind == "board":
        require(len(facts["nets"]) == 46 and len(facts["paths"]) == 5
                and len(facts["jumpers"]) == 7, "incomplete board routes")
    else:
        require(facts["device"]["model"] == "FR8029D" and facts["device"]["package"] == "QFN68"
                and len(facts["mux"]) == 48 and len(facts["i2c0"]["manual_bases"]) == 2,
                "incomplete chip profile")
    return facts


def compare(board, part, routes):
    """Compare independent pin maps and selected routes, never every alternate at once."""
    issues, checked, owners = [], [], {}
    for pad in sorted(board["pins"].keys() | part["pins"].keys()):
        actual, expected = board["pins"].get(pad), part["pins"].get(pad)
        if actual is None or actual != expected:
            issues.append(f"{pad} board pin {actual}, package pin {expected}")
    for role, requirements in routes.items():
        for endpoint, pad, function, select in requirements:
            actual = board["nets"].get(endpoint)
            for table in ("paths", "jumpers"):
                if endpoint in board[table]:
                    actual = board[table][endpoint]["pad"]
            if actual != pad:
                issues.append(f"{role} {endpoint} requires {pad}, found {actual}")
            if pad not in part["pins"]:
                issues.append(f"{role} {pad} not bonded")
            row = part["mux"].get(pad, {})
            found = row.get("functions", {}).get(function)
            if found != select:
                issues.append(f"{role} {pad} requires {function} mux {select}, found {found}")
            if pad in owners:
                issues.append(f"{pad} assigned to both {owners[pad]} and {role}")
            owners[pad] = role
            checked.append({"role": role, "endpoint": endpoint, "pad": pad,
                            "pin": part["pins"].get(pad), "wired": actual,
                            "function": function, "required": select, "observed": found,
                            "manual_page": row.get("page")})
    return {"checked": checked, "conflicts": issues}


def address_status(manual, sdk, rust):
    if sdk != rust:
        return "conflict"
    return "match" if manual and all(v == sdk for v in manual) else "review"


ROLES = ("i2c0", "usb", "led", "touch", "swd", "uart", "buzzer")


def firmware_routes(uses):
    """Read the selected EVB constants. Fail closed on unsupported Rust syntax."""
    common = DEVICES / "chips/freqchip/fr802x/common/src"
    board = (DEVICES / "boards/fr8029d-evb/src/lib.rs").read_text()
    routes = {
        "usb": [("OTG-DP", "PA0", "USB_DP", "6"), ("OTG-DM", "PA1", "USB_DM", "6")],
        "swd": [("SWCLK", "PB6", "CM33_SWCK", "8"), ("SWDIO", "PB7", "CM33_SWD", "8")],
        "uart": [("Debug_RX", "PC10", "USART2_RX", "1"), ("Debug_TX", "PC11", "USART2_TX", "1")],
    }
    base = None
    if "led" in uses:
        pin = one(re.findall(r"pub const LED_PIN: u8 = (\d+);", board), "LED pin")
        routes["led"] = [("D7", "PA"+pin, "GPIO_A"+pin, "0")]
    if "touch" in uses:
        touch = (common / "touchkey.rs").read_text()
        keys = one(re.findall(r"pub const TOUCH_KEYS:[^=]+=\s*\[([^]]+)\]", board), "touch keys")
        pads = re.findall(r"Electrode::(P[abc]\d+)", keys)
        require(len(pads) == 2, "touch key count")
        routes["touch"] = []
        for label, pin in zip(("TK2", "TK6"), pads):
            channel = one(re.findall(rf"\b{pin} = (\d+),", touch), "touch channel")
            routes["touch"].append((label, pin.upper(), "TK"+channel, "analog"))
    if "buzzer" in uses:
        pwm = (common / "pwm/hardware.rs").read_text()
        select = one(re.findall(r", (\d+) << \(PA4 \* 4\)\);", pwm), "PWM mux")
        pin = one(re.findall(r"const PA4: u8 = (\d+);", pwm), "PWM pad")
        routes["buzzer"] = [("Buzzer", "PA"+pin, "PWM_4", select)]
    if "i2c0" in uses:
        driver = (common / "i2c/hardware.rs").read_text()
        pins = one(re.findall(r"pub const I2C0_PINS:[^;]+::(P[a-c]\d+)(P[a-c]\d+);", board), "route")
        base = int(one(re.findall(r"const I2C0: Block = Block \{\s*base: (0x\w+),", driver), "base"), 16)
        pair = int(one(re.findall(r"MUX_LOW, 0xff << shift, (0x\w+) << shift", driver), "AF"), 16)
        routes["i2c0"] = [("J7.1", pins[0].upper(), "I2C0_SCK", str(pair & 15)),
                          ("J7.2", pins[1].upper(), "I2C0_SDA", str(pair >> 4))]
    return {role: routes[role] for role in uses}, base


def review(board, part, uses):
    require(uses and len(uses) == len(set(uses)), "select each active use once")
    routes, base = firmware_routes(uses)
    report = compare(board, part, routes)
    report.update(profile=PROFILE, device=part["device"], evidence=board["evidence"], package_page=part["package_page"],
                  compared_pins=len(board["pins"]), unbonded=part["unbonded"], review=[])
    for sign, pad in [("MIC+", "MIC_INP"), ("MIC-", "MIC_INN")]:
        if board["paths"][sign]["pad"] != pad:
            report["conflicts"].append("MIC1 polarity " + sign)
    if base is not None:
        i2c = part["i2c0"]
        decision = address_status([int(v, 16) for v in i2c["manual_bases"].values()],
                                  int(i2c["sdk_base"], 16), base)
        report["i2c0"] = dict(i2c, rust_base=f"0x{base:08X}", status=decision)
        if decision == "conflict":
            report["conflicts"].append("I2C0 SDK/Rust base mismatch")
        if decision == "review":
            report["review"].append("Conflicting I2C0 addresses. Resolve before changing MMIO.")
        if i2c["sdk_irq"] != i2c["manual_irq_p48"]:
            report["conflicts"].append("I2C0 IRQ mismatch")
        report["review"].append("Verify OTG-DP/DM isolation, pull-ups and rail voltage.")
    for name, route in board["jumpers"].items():
        if any(r["endpoint"] == name for r in report["checked"]):
            report["review"].append(f"Verify J2 {route['pair']} shunt and {name} load.")
    status = "conflict" if report["conflicts"] else "review" if report["review"] else "match"
    return dict(report, status=status)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    commands.add_parser("schematic").add_argument("board", type=Path)
    read = commands.add_parser("chip")
    read.add_argument("manual", type=Path, help="FR802x materials ZIP or reference PDF")
    read.add_argument("header", type=Path, help="SDK ZIP or device header")
    read.add_argument("--package", type=Path, help="package PDF if using separate files")
    read.add_argument("--selection", type=Path, help="selection PDF if using separate files")
    check = commands.add_parser("check")
    check.add_argument("board", type=Path)
    check.add_argument("chip", type=Path)
    check.add_argument("--use", nargs="+", choices=ROLES, required=True)
    args = parser.parse_args()
    try:
        if args.operation == "schematic":
            data = envelope("board", schematic(source(args.board, "board")))
        elif args.operation == "chip":
            data = envelope("chip", chip(source(args.manual, "manual"),
                                         source(args.package or args.manual, "package"),
                                         source(args.header, "header"),
                                         source(args.selection or args.manual, "selection")))
        else:
            inputs = {kind: json.loads(getattr(args, kind).read_text(encoding="utf-8"),
                                       object_pairs_hook=unique_pairs)
                      for kind in ("board", "chip")}
            data = review(unpack(inputs["board"], "board"), unpack(inputs["chip"], "chip"), args.use)
            data["inputs"] = {k: v["sha256"] for k, v in inputs.items()}
    except (OSError, ValueError, KeyError, TypeError, AttributeError, zipfile.BadZipFile, ElementTree.ParseError,
            subprocess.SubprocessError) as exc:
        parser.error(str(exc))
    print(json.dumps(data, indent=2, sort_keys=True))
    return {"match": 0, "conflict": 1, "review": 3}[data.get("status", "match")]


if __name__ == "__main__":
    sys.exit(main())
