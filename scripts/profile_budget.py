"""Compare reference application ELF footprints. Never start a target or read a probe."""
import argparse
import hashlib
import io
import re
import struct
import zlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
if __package__:
    from .acceptance import verify_group, budget_row, emit_budgets, check_profile, D, D_B, DP, DP_B, MH
    from .delivery import check_image_target, linked_bytes, startup
else:
    sys.path.insert(0, str(ROOT))
    from scripts.acceptance import verify_group, budget_row, emit_budgets, check_profile, D, D_B, DP, DP_B, MH
    from scripts.delivery import check_image_target, linked_bytes, startup
from scripts.arm_image import check_elf
from scripts import budget_compare as reference
from devices.scripts.firmware_budget import check_ram_sections, layout, measure, toolchain, tool_summary

# Reference PinPlan and resource IDs, never product wiring.
ROUTES = {"i2c": ["PB0", "PB1"], "spi": ["PB2", "PB3", "PB4", "PB5"],
          "pwm": ["PA4", "PWM4"], "adc": ["VBAT"], "watchdog": ["WDT"]}
PORTS = tuple(ROUTES)
TARGET = "thumbv8m.main-none-eabi"


def graph(chip, features, target, package=None):
    manifest = ROOT / "devices/firmware" / (chip + "-bringup") / "Cargo.toml"
    cmd = ["cargo", "tree", "--manifest-path", str(manifest), "--frozen", "--target", target,
           "-p", package or (chip + "-bringup"), "-e", "normal", "--prefix", "none",
           "--format", "{p}|{f}", "--features", ",".join(features)]
    return providers(subprocess.check_output(cmd, cwd=ROOT, text=True, timeout=120))


def providers(tree):
    result, ids = {}, {}
    for row in tree.splitlines():
        identity, flags = row.removesuffix(" (*)").split("|")
        name = identity.split()[0]
        if name == "moteframe-firmware-build":
            raise ValueError("host build helper in the normal target graph")
        if name in {"ble-controller", "fr802x-common", "ble-host-trouble", "trouble-host",
                    "fr8029dp-chip", "fr8029d-chip", "mh1902t-chip", "mh1902t-rt", "moteframe-ota",
                    "moteframe-runtime-freertos", "mh1902t-uart-irq", "moteframe-services", "moteframe-i2c",
                    "p256"} and ids.setdefault(name, identity) != identity:
            raise ValueError(f"multiple providers for {name}")
        result.setdefault(name, set()).update(filter(None, flags.split(",")))
    return result


def require(active, module, feature, enabled):
    if module not in active or (feature in active[module]) != enabled:
        raise ValueError(f"missing or indirectly enabled {module}/{feature}")


def radio_graph(profile, rtos, dp, slot):
    dual = profile.endswith("dual")
    signed = dp or profile.startswith("signed-")
    long = profile == "ota-dle" or signed
    role = "dual" if dual else "peripheral"
    if dp:
        flags = [role] + (["freertos"] if rtos else [])
        active = graph("fr8029dp", flags, TARGET, "fr8029dp-product-link")
        for mode in ("peripheral", "dual"):
            require(active, "fr8029dp-bringup", "ble-gatt-" + mode, role == mode)
        require(active, "fr8029dp-bringup", "freertos", rtos)
    else:
        flags = ["boot-slot-" + slot]
        if profile.startswith("ota"):
            flags.append("ble-gatt-ota-ab")
            if long:
                flags.append("ble-gatt-dle")
        else:
            flags.append(("ble-dual-role" if dual else "ble-peripheral") + ("-signed" if signed else ""))
        if rtos:
            flags.append("ble-gatt-freertos")
        active = graph("fr8029d", flags, TARGET)
        for name in ("a", "b"):
            require(active, "fr8029d-bringup", "boot-slot-" + name, slot == name)
        require(active, "fr8029d-bringup", "ble-gatt-freertos", rtos)
        require(active, "ble-controller", "data-length", long)
        require(active, "ble-host-trouble", "extended-mtu", long)
    require(active, "moteframe-ota", "release-auth", signed)
    for feature in ("central", "scan"):
        require(active, "trouble-host", feature, dual)
    for feature in ("radio-scan", "radio-initiator"):
        require(active, "fr802x-common", feature, dual)
    require(active, "ble-controller", "central", dual)
    require(active, "ble-host-trouble", "dual-role", dual)
    require(active, "ble-host-trouble", "central", dual)
    require(active, "fr8029dp-chip" if dp else "fr8029d-chip", "radio-initiator", dual)
    require(active, "fr8029dp-chip" if dp else "fr8029d-chip", "radio-scan", dual)
    if ("p256" in active) != signed or "moteframe-services" in active:
        raise ValueError("unexpected release or service dependency")
    return flags


def maintenance_address(device, pin, flags):
    # Mirror build/ota_identity.rs with the expected CI inputs.
    domain = b"FR29 layout-v2 maintenance address" + device
    address = bytearray(hashlib.sha256(domain + pin + flags).digest()[:6])
    address[5] |= 0xc0
    if address in (bytes(5) + b"\xc0", b"\xff"*6):
        address[0] ^= 1
    return bytes(address)


def check_identity(payload, opposite, profile, rtos, slot):
    pin = struct.pack("<II", len(opposite), zlib.crc32(opposite)) + hashlib.sha256(opposite).digest()
    flags = bytes([slot == "b", rtos, profile == "ota-dle", profile in ("peripheral", "dual")])
    if pin not in payload or maintenance_address(bytes.fromhex("0123456789abcdef"), pin, flags) not in payload:
        raise ValueError("wrong pinned image or maintenance identity")


def reservations(dp, top, diag, tasks):
    if dp:
        if diag is not None or tasks is not None:
            raise ValueError("unexpected separate DP reservation")
        return 0
    if diag is None or diag["sh_addr"] != top or diag["sh_size"] != 256:
        raise ValueError("missing or misplaced diagnostic reservation")
    return 256


def check_release(values, payload, dp, rtos, dual, slot):
    if dp:
        # See ab_layout::IDENTITY_OFFSET and the reference DPAB record.
        offset = (16 + 51) * 4
        expected = struct.pack("<4sHBBB3xI16s", b"DPAB", 2, 1 + rtos, 1 + dual,
                               1 if slot == "a" else 2, 17, b"MoteFR8029DP-EV1")
        if payload[offset:offset+len(expected)] != expected:
            raise ValueError("expected DP candidate identity and sequence 17")
        return
    check_signed_binding(values, payload, rtos, dual, slot, reference.SIGNED_KEY, reference.SIGNED_DEVICE,
                         reference.SIGNED_CLASS, reference.SIGNED_SEQUENCE)


def check_signed_binding(values, payload, rtos, dual, slot, public, device, release_class, sequence):
    """Check a linked image against the caller's independent provisioning inputs."""
    if values.get("__gatt_release_sequence") != sequence:
        raise ValueError("wrong signed candidate sequence")
    if any(values.get(f"__gatt_release_class_{i}") != word
           for i, word in enumerate(struct.unpack("<4I", release_class))):
        raise ValueError("wrong signed budget release class")
    if payload.count(public) != 1:
        raise ValueError("wrong signed budget public key")
    domain = (b"FR29 signed release" + release_class
              + struct.pack("<IB", sequence, dual) + public)
    pin = hashlib.sha256(domain).digest() + bytes(8)
    flags = bytes([slot == "b", rtos, True, False])
    if maintenance_address(device, pin, flags) not in payload:
        raise ValueError("wrong signed budget maintenance address")
    name = b"FR29-RTOS" if rtos else b"FR29-XN01"
    if payload.count(b"\x02\x01\x06\x0a\x09"+name+b"\x0b\xff\xff\xff"+device) != 1:
        raise ValueError("wrong signed maintenance advertisement")


def check_repeat(path, blob):
    # Both links straddle the randomized signer. Include non-loadable ELF sections.
    for original, data in ((path, blob), (path.with_suffix(".bin"), path.with_suffix(".bin").read_bytes())):
        other = original.parent / "repeat" / original.name
        if (not other.is_file() or other.is_symlink() or original.samefile(other)
                or other.read_bytes() != data):
            raise ValueError(f"missing, aliased or different signed repeat: {original.name}")


def radio_elf(path, blob, profile, rtos, dp, slot):
    from elftools.elf.elffile import ELFFile

    elf = ELFFile(io.BytesIO(blob))
    check_elf(elf, "fr8029dp" if dp else "fr8029d")
    check_ram_sections(elf.iter_sections())
    symbols = {s.name: s for s in elf.get_section_by_name(".symtab").iter_symbols()}
    values = {name: s["st_value"] for name, s in symbols.items()}
    dual = profile.endswith("dual")
    signed = dp or profile.startswith("signed-")
    if values["__dual" if dp else "__dual_role"] != int(dual):
        raise ValueError("wrong role")
    if not dp:
        if (values["__signed_release"] != int(signed) or not values.get("__gatt_ota_ab")
                or bool(values.get("__gatt_dle")) != (signed or profile == "ota-dle")
                or any("central" in name for name in symbols) != dual):
            raise ValueError("wrong release, packet length or retained Central code")
    if any("p256" in name for name in symbols) != signed:
        raise ValueError("wrong retained verifier")
    origin = {"a": 0x10080000 if dp else 0x10006000, "b": 0x10042000}[slot]
    start = "__dp_ab_start" if dp else "__boot_slot_start"
    if values[start] != origin or values[start.replace("start", "end")] - origin != 216 * 1024:
        raise ValueError(f"expected reference slot {slot}")
    payload = bytearray()
    for address, chunk in sorted((s["p_paddr"], s.data()) for s in elf.iter_segments()
                                 if s["p_type"] == "PT_LOAD" and s["p_filesz"]):
        if address != origin + len(payload):
            raise ValueError("discontinuous Flash payload")
        payload.extend(chunk)
    if not payload or payload != path.with_suffix(".bin").read_bytes():
        raise ValueError("ELF and packed candidate differ")
    if signed:
        check_release(values, payload, dp, rtos, dual, slot)
    else:
        other = path.with_name(("freertos" if rtos else "bare") + ("-b.bin" if slot == "a" else "-a.bin"))
        check_identity(payload, other.read_bytes(), profile, rtos, slot)
    bottom, top = values["__stack_bottom"], values["__stack_top"]
    data, bss = (elf.get_section_by_name(n) for n in (".data", ".bss"))
    begin = data["sh_addr"]
    end = bss["sh_addr"] + bss["sh_size"]
    if not 0x20000000 <= begin <= begin + data["sh_size"] <= bss["sh_addr"] <= end <= bottom < top:
        raise ValueError("invalid static RAM layout")
    msp = (4096 if rtos else 38912) if dp else (1792 if rtos else 22272 + 8192*dual + 16384*signed)
    if top - bottom != msp or int.from_bytes(payload[:4], "little") != top:
        raise ValueError("wrong MSP reservation")
    stacks = ("idle_stack", "heartbeat_stack") if dp else ("fr29_idle_task_stack", "fr29_ble_task_stack")
    ram = layout(elf, "fr8029dp" if dp else "fr8029d", origin, symbols, stacks if rtos else ())
    tasks = 0
    section = elf.get_section_by_name(".freertos_stacks")
    diagnostic = reservations(dp, top, elf.get_section_by_name(".diagnostics"), section)
    if rtos:
        sizes = [symbols[n]["st_size"] for n in stacks]
        if sizes != [1024, 32768 if dp else 21504 + 8192*dual + 16384*signed]:
            raise ValueError("wrong FreeRTOS reservation")
        tasks = sum(sizes)
        lo, hi = (bss["sh_addr"], end) if dp else (section["sh_addr"], bottom)
        if not dp and (lo < end or section["sh_size"] != tasks or lo + tasks > hi):
            raise ValueError("invalid separate task stacks")
        for addr, size in sorted(zip((values[n] for n in stacks), sizes)):
            if addr < lo or addr + size > hi:
                raise ValueError("task stacks overlap or leave reservation")
            lo = addr + size
    elif section or any(n in symbols for n in stacks):
        raise ValueError("unexpected RTOS stacks")
    return len(payload), end - begin, msp, tasks, diagnostic, ram


# Independent labels for the feature tuples printed in the wireless report.
RADIO_FLAGS = {
    "digest": {"ota": ("boot-slot-a", "ble-gatt-ota-ab"),
               "ota-dle": ("boot-slot-a", "ble-gatt-ota-ab", "ble-gatt-dle"),
               "peripheral": ("boot-slot-a", "ble-peripheral"),
               "dual": ("boot-slot-a", "ble-dual-role")},
    "signed": {"signed-peripheral": ("boot-slot-a", "ble-peripheral-signed"),
               "signed-dual": ("boot-slot-a", "ble-dual-role-signed")},
    "dp": {"peripheral": ("peripheral",), "dual": ("dual",)},
}


def reject_false_header(blob, *readers):
    """Exercise actual budget entry points, not only the common parser."""
    # Flip one unreviewed e_flags bit without touching any executable byte.
    bad = blob[:36] + bytes([blob[36] ^ 8]) + blob[37:]
    for read in readers:
        try:
            read(bad)
        except ValueError as error:
            if str(error) != "expected ARM ELF32 soft-float executable":
                raise
        else:
            raise ValueError("unexpected ARM image flags accepted")


def reject_false_symbols(blob, stacks, identity):
    """Change copies of real ARM metadata while preserving the application bytes."""
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(blob))
    table = elf.get_section_by_name(".symtab")

    def reject(data, claimed, expected):
        try:
            linked_bytes(data, claimed, **identity)
        except ValueError as error:
            if not str(error).startswith(expected):
                raise
        else:
            raise ValueError("invalid product symbol accepted")

    # Exercise an otherwise invisible local stack alias in .bss.
    if b"heartbeat_stack\0" not in blob:
        raise ValueError("expected reference task stack")
    reject(blob.replace(b"heartbeat_stack\0", b"heartb_stack.0\0\0"), ["idle_stack"], "ambiguous task")
    for name, expected in (("heartbeat_stack", "invalid task stack"), ("vTaskStartScheduler", "invalid FreeRTOS")):
        index, = [i for i, symbol in enumerate(table.iter_symbols()) if symbol.name == name]
        copy = bytearray(blob)
        offset = table["sh_offset"] + index * table["sh_entsize"]
        # ELF32 st_shndx sits at byte 14, separate from the value and size.
        struct.pack_into("<H", copy, offset + 14, elf.get_section_index(".ARM.attributes"))
        reject(bytes(copy), stacks, expected)


def report(group, identity, flags, blob, sizes, baseline):
    chip, runtime, profile = identity[:3]
    mh = group == "mh"
    if mh:
        expected = ("sdk-reference",) + (() if profile == "off" else
                   ("i2c", "spi", "pwm", "adc", "watchdog") if profile == "all" else (profile,))
    else:
        slot = identity[3]
        expected = RADIO_FLAGS[group][profile]
        if slot == "b" and group != "dp":
            expected = ("boot-slot-b", *expected[1:])
    if runtime == "freertos":
        expected += ("freertos" if mh or group == "dp" else "ble-gatt-freertos",)
    if tuple(flags) != expected:
        raise ValueError("report features disagree with matrix")
    variant = profile if mh else ",".join(flags)
    name = f"{group}/{runtime}/{variant}" + ("" if mh else f"/{slot.upper()}")
    check_profile(group, identity, sizes[:2])
    load, static, msp, tasks, diagnostic, ram = sizes
    print(f"| {name} | {load} | {load-baseline[0]:+} | {static} | {static-baseline[1]:+} | "
          f"{msp} | {tasks} | {diagnostic} | {ram['free']} | {ram['largest_gap']} | {hashlib.sha256(blob).hexdigest()} |")
    return budget_row(group, identity, sizes, hashlib.sha256(blob).hexdigest())


def radio(group, folder):
    dp = group == "dp"
    profiles = {slot: {k: v for k, v in table.items()
                       if dp or k.startswith("signed-") == (group == "signed")}
                for slot, table in (("a", DP if dp else D), ("b", DP_B if dp else D_B))}
    chip = "fr8029dp" if dp else "fr8029d"
    verify_group(group, [(chip, r, key, slot) for r in ("bare", "freertos")
                         for slot, table in profiles.items() for key in table])
    rows, deltas = [], []
    for rtos, runtime in enumerate(("bare", "freertos")):
        seen = {}
        for slot, table in profiles.items():
            for profile in table:
                flags = radio_graph(profile, rtos, dp, slot)
                stem = (f"ble-gatt-{profile}-{'rtos' if rtos else 'bare'}-{slot.upper()}-17" if dp else
                        f"{runtime}-{slot}-{profile.removeprefix('signed-')}")
                path = folder / (stem + ".elf")
                blob = path.read_bytes()
                if group == "signed":
                    check_repeat(path, blob)
                sizes = radio_elf(path, blob, profile, rtos, dp, slot)
                if not seen:
                    reject_false_header(blob, lambda data: radio_elf(path, data, profile, rtos, dp, slot))
                seen[slot, profile] = sizes
                base = "ota" if profile.startswith("ota") else profile.replace("dual", "peripheral")
                rows.append(report(group, (chip, runtime, profile, slot), flags, blob,
                                   sizes, seen[slot, base]))
                if slot == "b":
                    diff = [sizes[i] - seen["a", profile][i] for i in range(4)]
                    deltas.append(f"| {runtime}/{profile} | " + " | ".join(f"{v:+}" for v in diff) + " |")
    print("\n| Slot B minus A | Flash | Static | MSP | Tasks |\n|---|---:|---:|---:|---:|")
    print("\n".join(deltas))
    return rows


def peripheral_graph(active, ports, rtos):
    require(active, "mh1902t-bringup", "freertos", rtos)
    if ("moteframe-runtime-freertos" in active) != rtos:
        raise ValueError("unexpected MH1902T task runtime provider")
    spec = {"board": {"provides": ["routes"], "pins": ["PA0", "PA1", "PC0", "PC1", "PC2", "PC3", "PC4"]}}
    for name in PORTS:
        spec[name] = {"requires": ["board"], "after": ["board"], "needs": ["routes"], "pins": ROUTES[name]}
        for package in ("mh1902t-bringup", "mh1902t-chip"):
            require(active, package, name, name in ports)
    # Keep the published M4 profiles comparable. Interrupt UARTs have a separate matrix.
    if "mh1902t-uart-irq" in active:
        raise ValueError("unexpected UART IRQ provider in M4 peripheral graph")
    for package in ("mh1902t-bringup", "mh1902t-chip"):
        require(active, package, "uart1", False)
        require(active, package, "uart2", False)
    if ("moteframe-i2c" in active) != ("i2c" in ports) or "moteframe-services" in active:
        raise ValueError("unexpected bus or service provider")
    return startup(spec, ["board", *ports])


def reference_routes(source, chip):
    # Fail closed on reference route or pin-table edits until the profile is reviewed.
    block = source.split("for route in [", 1)[1].split("] {", 1)[0]
    compact = re.sub(r"\s+", "", block)
    expected = ('Route::Uart0,Route::Jtag,#[cfg(feature="uart1")]Route::Uart1,'
                '#[cfg(feature="i2c")]Route::I2c0,'
                '#[cfg(feature="spi")]Route::Spi0,#[cfg(feature="pwm")]Route::Pwm4Pa4,')
    mixed = '#[cfg(feature="uart2")]ifpins.reserve_uart2_pc10().is_err(){fail(30)}'
    if (re.sub(r"\s+", "", source).count(mixed) != 1
            or re.sub(r"\s+", "", chip).count("UART2_PC10:[(Pad,u8);2]=[(Pad::Pc10,0),(Pad::Pc15,3)]") != 1):
        raise ValueError("review UART2 RX/TX pad selection")
    if compact != expected:
        raise ValueError("review reference route selection")
    for route, pads in {"Uart0": ["PA0", "PA1"], "Uart1": ["PD4", "PD5"],
                        "Jtag": ["PC4", "PC3", "PC2", "PC1", "PC0"],
                        "I2c0": ROUTES["i2c"], "Spi0": ROUTES["spi"], "Pwm4Pa4": ["PA4"]}.items():
        row = re.findall(rf"^ +Self::{route}(?: \| Self::\w+)* => &\[([^]]+)\]", chip, re.M)
        if len(row) != 1 or [p.upper() for p in re.findall(r"Pad::(P\w+)", row[0])] != pads:
            raise ValueError("review chip pad mapping")


def check_ir(ir, ports):
    for feature, marker in (("pwm", "3pwm5start"), ("watchdog", "8watchdog13start_tracked")):
        if (marker in ir) != (feature in ports):
            raise ValueError(f"unexpected optimized reference path: {feature}")


def peripherals(work):
    from scripts.mh1902t_layout import Layout, inspect
    verify_group("mh", [("mh1902t", r, key) for r in ("bare", "freertos") for key in MH])
    rows = []
    target = "thumbv7m-none-eabi"
    check_image_target(target)
    binary = "mh1902t-reference"
    manifest = ROOT / "devices/firmware/mh1902t-bringup/Cargo.toml"
    reference_routes((manifest.parent / "src/optional.rs").read_text(),
                     (ROOT / "devices/chips/megahunt/mh1902t/src/lib.rs").read_text())
    for rtos, runtime in enumerate(("bare", "freertos")):
        for key in MH:
            ports = PORTS if key == "all" else () if key == "off" else (key,)
            flags = ["sdk-reference", *ports] + (["freertos"] if rtos else [])
            active = graph("mh1902t", flags, target)
            peripheral_graph(active, ports, rtos)
            ir = work / f"{runtime}-{key}.ll"
            subprocess.run(["cargo", "rustc", "--frozen", "--manifest-path", str(manifest), "--bin", binary,
                            "--release", "--target", target, "--target-dir", work, "--features", ",".join(flags),
                            "--", f"--emit=llvm-ir={ir}"],
                           cwd=ROOT, check=True, timeout=300)
            check_ir(ir.read_text(), ports)
            blob = (work / target / "release" / binary).read_bytes()
            image = measure(blob, "mh1902t", rtos)
            # The independent reader must also accept the original small
            # image with IRQ9, folded bare traps and the reference C policy.
            layout = Layout(flash=(0x01000000, 0x01009000), image_start=0x01001000, image_bytes=32768,
                            ram=(0x20000000, 0x20010000), msp_bytes=2048, runtime=runtime,
                            irqs=("timer0",), bare_traps=not rtos,
                            tasks={"idle": (1024, 68), "heartbeat": (1024, 68)} if rtos else {})
            result = inspect(blob, layout)
            if (result["image_span"], result["static_bytes"], result["task_stack_bytes"]) != (
                    image["load"], image["static"], image["task_stacks"]):
                raise ValueError("MH1902T layout disagrees with reference budget")
            # Exercise the downstream reader against real linked reference artifacts.
            stacks = ["idle_stack", "heartbeat_stack"] if rtos else []
            identity = dict(chip="mh1902t", target=target, runtime=runtime)
            evidence = linked_bytes(blob, stacks, **identity)
            if key == "off":
                reject_false_header(blob, lambda data: measure(data, "mh1902t", rtos),
                                    lambda data: linked_bytes(data, stacks, **identity))
                # Change only e_machine to EM_RISCV in memory. No artifact is rewritten.
                foreign = blob[:18] + struct.pack("<H", 243) + blob[20:]
                try:
                    linked_bytes(foreign, stacks, **identity)
                except ValueError as error:
                    if str(error) != "expected a linked ARM image":
                        raise
                else:
                    raise ValueError("foreign product ELF accepted")
                # Also exercise the original, correctly hashed file with false claims.
                cases = [
                    (stacks, dict(chip="fr8029d", target="thumbv8m.main-none-eabi"), "unverified chip"),
                    (stacks, dict(target="thumbv7m-none-eabihf"), "unverified chip"),
                    ([], dict(runtime="bare" if rtos else "freertos"), "unverified runtime"),
                ]
                if rtos:
                    cases.append((["idle_stack"], {}, "unverified runtime"))
                    reject_false_symbols(blob, stacks, identity)
                for claims, changes, diagnostic in cases:
                    try:
                        linked_bytes(blob, claims, **(identity | changes))
                    except ValueError as error:
                        if not str(error).startswith(diagnostic):
                            raise
                    else:
                        raise ValueError("false product identity accepted")
            if evidence != dict(flash=image["load"], static_ram=image["static"], msp=image["msp"],
                                tasks=image["task_stacks"], elf_sha256=image["sha256"]):
                raise ValueError("product reader disagrees with reference ELF")
            from elftools.elf.elffile import ELFFile
            elf = ELFFile(io.BytesIO(blob))
            names = {s.name for s in elf.get_section_by_name(".symtab").iter_symbols()}
            for port in ("i2c", "adc", "spi"):
                if (port.upper() + "_SAMPLE" in names) != (port in ports):
                    raise ValueError("peripheral sample marker mismatch")
            sizes = tuple(image[k] for k in ("load", "static", "msp", "task_stacks", "reserved_diagnostics", "ram"))
            if key == "off":
                base = sizes
            rows.append(report("mh", ("mh1902t", runtime, key), flags, blob, sizes, base))
    return rows


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("group", choices=("signed-key", "signed", "digest", "dp", "mh"))
    parser.add_argument("folder", nargs="?", type=Path)
    args = parser.parse_args()
    if (args.group == "mh") != (args.folder is None):
        parser.error("provide the matching image directory for radio groups only")
    if args.group == "signed-key":
        with (args.folder / "public.sec1").open("xb") as stream:
            stream.write(reference.SIGNED_KEY)
        return
    print("### Reference ELF budgets (bytes, stack reservations only)\n")
    tools = toolchain()
    print(tool_summary(tools), end="\n\n")
    print("| Profile | Flash | Δ | Static | Δ | MSP | Tasks | Diagnostics | Free RAM | Largest gap | ELF SHA-256 |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|")
    if args.group == "mh":
        with tempfile.TemporaryDirectory(prefix="mf-ports-") as work:
            rows = peripherals(Path(work))
    else:
        rows = radio(args.group, args.folder)
    if args.group == "signed":
        print(f"\nMatched {len(rows)} repeated ELF and payload pairs. "
              f"Budget public key SHA-256: `{reference.signed_inputs()['public_sha256']}`")
    emit_budgets(args.group, rows, tools)
    if __package__:
        from .assurance import receipt
    else:
        from assurance import receipt
    receipt(args.group)


if __name__ == "__main__":
    main()
