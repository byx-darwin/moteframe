"""Independent FR802x expectations for the offline CI profile matrix."""
from pathlib import Path
import struct
import sys

TOOLS = Path(__file__).resolve().parents[1] / "devices/firmware/fr8029d-bringup/tools"


def single_graph(package, feature):
    """Expected library units, including implicit optional dependencies."""
    expected = {}
    common = feature
    if package == "fr8026d-chip":
        root = {feature}
        if feature in ("touchkey", "pwm"):
            root.add("gpio")
        if feature in ("qspi", "radio", "ota"):
            root.add("jedec")
        if feature == "radio":
            root.add("factory-trim")
            common = "radio-registers"
        if feature == "ota":
            common = "qspi"
            root.add("qspi")
            expected.update(moteframe_ota={"sha256"}, sha2=set(), digest={"block-buffer", "core-api", "default"},
                            generic_array={"more_lengths"}, typenum=set(), block_buffer=set(),
                            cfg_if=set(), crypto_common=set(), version_check=set())
        expected["fr8026d_chip"] = root
        if feature == "gpio":
            return expected
        root.add("fr802x-common")
    elif package != "fr802x-common":
        raise ValueError("unknown single-feature root")
    active = {common}
    expected["fr802x_common"] = active
    if common in ("pwm", "touchkey"):
        active.add("gpio")
    if common in ("touchkey", "battery", "saradc"):
        active.add("pmu")
    if active & {"pmu", "trng", "i2c"}:
        expected["critical_section"] = set()
    if common == "i2c":
        expected["moteframe_i2c"] = {"controller"}
    if common == "radio-registers":
        active.update(("radio-records", "factory-trim"))
    if common == "spi-master":
        expected.update(moteframe_core=set(), embedded_hal=set())
    return expected


def package_matches(name, identity):
    # Cargo omits the name in a path ID if the directory already has that name.
    root = TOOLS.parents[3]
    paths = {"fr8026d_chip": "devices/chips/freqchip/fr802x/fr8026d",
             "fr802x_common": "devices/chips/freqchip/fr802x/common",
             "moteframe_core": "crates/moteframe-core", "moteframe_i2c": "crates/moteframe-i2c",
             "moteframe_ota": "devices/crates/moteframe-ota"}
    source, separator, package = identity.partition("#")
    expected = name.replace("_", "-") if name != "version_check" else name
    if name in paths:
        folder = root / paths[name]
        if source != "path+" + folder.as_uri():
            return False
        if "@" not in package and folder.name == expected:
            package = expected + "@" + package
    elif source != "registry+https://github.com/rust-lang/crates.io-index":
        return False
    return bool(separator and package.partition("@")[0] == expected and package.partition("@")[2])


def single(units, package, feature):
    expected = single_graph(package, feature)
    seen = set()
    for unit in units:
        if unit.get("reason") != "compiler-artifact" or unit["target"]["kind"] == ["custom-build"]:
            continue
        name = unit["target"]["name"]
        if (unit["target"]["kind"] != ["lib"] or not package_matches(name, unit.get("package_id", ""))
                or name in seen or name not in expected or set(unit["features"]) != expected[name]):
            raise ValueError(f"{package}/{feature}: unexpected {name} or features {unit['features']}")
        seen.add(name)
    if seen != expected.keys():
        raise ValueError(f"{package}/{feature}: missing {sorted(expected.keys()-seen)}")


def firmware_features(group, key):
    """Full resolved root features. Keep separate from the Cargo invocation."""
    if key == "boot":
        return set("boot-watchdog fr8026d-chip ota product-ota qspi".split())
    active = set("ble-gatt-probe ble-gatt-profile ble-gatt-event-driven".split())
    if key.endswith("-long") or key == "long-lint":
        active.add("ble-gatt-dle")
    if key.removeprefix("stig-").startswith("freertos"):
        active.add("ble-gatt-freertos")
    if group == "central":
        active.update(("ble-central-board", "ble-central-radio-records"))
        if key.endswith("-lint"):
            return active
    active.update(("ble-adv-cold", "ble-adv-probe", "ble-connect-probe", "ble-gatt-board"))
    if group == "fr26":
        active.update(("fr8026d-radio", "fr8026d-backend"))
        if key.startswith("stig-"):
            active.update(("fr8026d-maintenance", "fr8026d-bringup", "ble-gatt-encryption"))
        return active
    if key.endswith("-sram"):
        active.add("ble-gatt-mac-probe")
    else:
        active.update(("ble-adv-cold-xip", "ble-gatt-xip"))
        if group != "central":
            active.add("ble-gatt-xip-compact")
    if group in ("touch", "m4"):
        active.update(("touchkey-feedback", "fr8029d-evb"))
        if group == "m4":
            active.add("m4-peripherals")
    elif group == "mic1":
        active.update(("fr8029d-evb", "mic1-acquisition", "mic1-config-layout-v1", "qspi-config"))
    elif group == "secure_gatt":
        active.update(("wearable-secure-probe", "wearable-product-ota", "ota-v1",
                       "ble-gatt-ota", "qspi-config", "ble-gatt-encryption"))
    elif group != "central":
        raise ValueError("unknown profile")
    return active


def reader():
    # Use the firmware project's existing, offline, standard-library ELF reader.
    sys.path.insert(0, str(TOOLS))
    try:
        import gatt_notify_memory
        return gatt_notify_memory
    finally:
        sys.path.pop(0)


def layout(group, key, rtos, sram, maintenance):
    """Independent (vector, data, MSP start, MSP end, task bytes) from the reference linker maps."""
    if group == "fr26" and key == "boot":
        return 0x20002000, 0x20007000, 0x20007200, 0x20008000, 0
    if maintenance:
        # check_maintenance.sh's synthetic grant, never an address from the ELF.
        size = 46*1024 if rtos else 0
        return 0x10020000, 0x20001A00, 0x20007000+size, 0x20018000, size
    if sram:
        if key.endswith("-long"):
            return ((0x20005C00, 0x20001A00, 0x20005900, 0x20005B00, 14336) if rtos else
                    (0x20006400, 0x20001A00, 0x20002400, 0x20006300, 0))
        if group == "m4":
            return ((0x20006400, 0x20002400, 0x20006100, 0x20006300, 14848) if rtos else
                    (0x20007000, 0x20002600, 0x20003000, 0x20006F00, 0))
        return ((0x20007000, 0x20003000, 0x20006D00, 0x20006F00, 14848) if rtos else
                (0x20007A00, 0x20003000, 0x20003A00, 0x20007900, 0))
    if group == "secure_gatt":
        return ((0x10002000, 0x20003000, 0x2000EC00, 0x2000F300, 45056) if rtos else
                (0x10002000, 0x20003000, 0x20004800, 0x2000FF00, 0))
    data = 0x20002F00 if rtos and group == "mic1" else 0x20003000
    return ((0x10002000, data, 0x20007800, 0x20007F00, 17408) if rtos else
            (0x10002000, data, 0x20004000, 0x20009700, 0))


def check_vectors(blob, offset, function, rtos):
    slots = {16: "fr29_baseband_irq", 32: "fr29_timer_irq"}
    if rtos:
        slots.update({11: "SVC_Handler", 14: "PendSV_Handler", 15: "SysTick_Handler"})
    for slot, name in slots.items():
        if struct.unpack_from("<I", blob, offset+slot*4)[0] != function(name):
            raise ValueError(f"incorrect vector for {name}")


def check_map(blob, sections, names, symbols, code, data, expected, boot, maintenance):
    origin, ram, bottom, top, tasks = expected

    def section(name, kind, flags):
        row = names.get(name)
        if not row or row[1] != kind or row[2] & 7 != flags:
            raise ValueError(f"invalid section {name}")
        return row

    def bind(name, address):
        if symbols.get(name, (None,))[0] != address:
            raise ValueError(f"incorrect linker symbol {name}")

    if (len(sections) != len(names) or code[3] != origin or data[2] != ram or code[4] != code[5]
            or code[1] < 116 or code[1]+code[4] > data[1] or ram+data[5] > bottom-tasks):
        raise ValueError("wrong load mapping or overlap with reserved stacks")
    bind("__stack_bottom", bottom)
    bind("__stack_top", top)
    bind("__vectors" if boot else "__vector_table", origin)
    vector = section(".vectors", 1, 2)
    text = section(".text", 1, 6)
    unwind = section(".ARM.exidx", 0x70000001, 2)
    if (unwind[3] != (text[3]+text[5]+3) & ~3 or unwind[4]-code[1] != unwind[3]-origin
            or not unwind[5] or unwind[5] % 8 or unwind[3]+unwind[5] != origin+code[4]):
        raise ValueError("incomplete ARM exception index")
    init = section(".data", 1, 7 if maintenance or origin < 0x20000000 else 3)
    zero = section(".bss", 8, 3)
    if (vector[3:6] != (origin, code[1], 268 if boot else 320)
            or text[3] < origin+vector[5] or text[4]-code[1] != text[3]-origin
            or not text[3] < text[3]+text[5] <= origin+code[4]
            or init[3:6] != (ram, data[1], data[4]) or zero[3] < ram+data[4]):
        raise ValueError("ELF sections disagree with load segments")
    bind("__sidata", data[3])
    bind("__sdata", ram)
    bind("__edata", ram+data[4])
    bind("__sbss", zero[3])
    end = zero[3]+zero[5]
    bind("__ebss", end)
    if boot:
        if zero[5] or end > bottom or data[5] != data[4]:
            raise ValueError("unexpected supervisor BSS")
    else:
        diagnostics = section(".diagnostics", 8, 3)
        if diagnostics[3] != (end if maintenance else top) or diagnostics[5] != 256:
            raise ValueError("unexpected diagnostics region")
        bind("__diagnostics_start", diagnostics[3])
        if ram+data[5] != end+(256 if maintenance else 0):
            raise ValueError("incorrect PT_LOAD memory size")

    # The shared reader returns addresses, sizes and indexes. Keep the ELF
    # symbol type here too, so objects cannot stand in for executable handlers.
    tool = reader()
    table = names[".symtab"]
    strings = sections[table[6]]
    kinds = {}
    for off, _, _, info, _, idx in tool.elf_rows(blob, table[4], table[9], table[5]//table[9], tool.SYMBOL):
        if not idx:
            continue
        start = strings[4]+off
        name = blob[start:blob.index(b"\x00", start)].decode("ascii", "replace")
        kinds.setdefault(name, []).append(info & 15)

    def function(name):
        value, size, index = symbols.get(name, (0, 0, 0))
        if (not 0 < index < len(sections) or sections[index] != text or kinds.get(name) != [2] or not value & 1
                or not text[3] <= value-1 < value-1+size <= text[3]+text[5]):
            raise ValueError(f"invalid Thumb function {name}")
        return value

    function("Reset_Handler")
    if not boot:
        check_vectors(blob, code[1], function, bool(tasks))
    if tasks:
        for name in ("xTaskCreateStatic", "vTaskStartScheduler"):
            function(name)
        region = section(".freertos_stacks", 8, 3)
        if region[3] != bottom-tasks or region[5] != tasks:
            raise ValueError("incorrect FreeRTOS reservation")
        spans = []
        for name, length in (("fr29_ble_task_stack", tasks-1024), ("fr29_idle_task_stack", 1024)):
            start, size, index = symbols.get(name, (0, 0, 0))
            if (not 0 < index < len(sections) or sections[index] != region or kinds.get(name) != [1]
                    or size != length or start % 8
                    or not region[3] <= start < start+size <= bottom):
                raise ValueError(f"incorrect stack object {name}")
            spans.append((start, start+size))
        first, second = sorted(spans)
        if first[1] != second[0]:
            raise ValueError("overlapping FreeRTOS stacks")
    elif ".freertos_stacks" in names or any(k in symbols for k in (
            "fr29_ble_task_stack", "fr29_idle_task_stack", "xTaskCreateStatic", "vTaskStartScheduler")):
        raise ValueError("unexpected kernel in bare image")


def arm_attributes(data, chip, flags):
    """Strict subset emitted by the pinned FR802x linker, one AEABI file record.

    Accept only known string tags and single-byte integer attributes. Reject
    new encodings for review instead of guessing how many bytes to skip.
    """
    if __package__:
        from .delivery import arm_contract
    else:
        from delivery import arm_contract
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
        elif tag in (6, 7, 8, 9, 14, 17, 18, 20, 21, 23, 24, 25, 28, 30, 34, 38) and data[offset] < 128:
            fields[tag] = data[offset]
            offset += 1
        else:
            raise ValueError("unreviewed ARM attribute encoding")
    # Pinned FR802x references explicitly declare both Tag_ARM_ISA_use and Tag_THUMB_ISA_use.
    if fields.get(8) != 0 or fields.get(9) != 3:
        raise ValueError("missing or unexpected ARM or Thumb ISA use")
    if fields.get(5, b"cortex-m33") != b"cortex-m33":
        raise ValueError("unexpected reference CPU")
    arm_contract(chip, "thumbv8m.main-none-eabi", fields.get(6), fields.get(7), flags, fields.get(28, 0))


def inspect(blob, group, key):
    tool = reader()
    if len(blob) < tool.ELF_HEADER.size:
        raise ValueError("truncated ARM ELF")
    header = tool.ELF_HEADER.unpack_from(blob)
    if (header[0][:7] != b"\x7fELF\x01\x01\x01" or header[1:4] != (2, 40, 1)
            or header[8] != tool.ELF_HEADER.size or header[7] != 0x05000200):
        raise ValueError("expected ARM ELF32 soft-float executable")
    programs = tool.elf_rows(blob, header[5], header[9], header[10], tool.PROGRAM)
    sections, names, symbols = tool.elf_sections_and_symbols(blob, header)
    if any(s[1] != 8 and s[4]+s[5] > len(blob) for s in sections):
        raise ValueError("truncated section")
    attributes = names.get(".ARM.attributes")
    if (not attributes or attributes[1] != 0x70000003 or attributes[2] or
            sum(row[1] == 0x70000003 for row in sections) != 1):
        raise ValueError("missing or ambiguous ARM attributes section")
    start, size = attributes[4:6]
    arm_attributes(blob[start:start+size], "fr8026d" if group == "fr26" else "fr8029d", header[7])
    loads = sorted((p for p in programs if p[0] == 1), key=lambda p: p[3])
    if len(loads) != 2 or any(not 0 < p[4] <= p[5] or p[1]+p[4] > len(blob) for p in loads):
        raise ValueError("missing or truncated PT_LOAD")
    code, data = loads
    vector = code[3]
    boot = group == "fr26" and key == "boot"
    maintenance = group == "fr26" and key.startswith("stig-")
    rtos = key.removeprefix("stig-").startswith("freertos")
    sram = (group == "fr26" and not maintenance) or key.endswith("-sram")
    vector_size = 268 if boot else 320
    if (code[2] != vector or vector % 512 or code[6] != 5 or code[4] < vector_size+2
            or code[3]+code[4] != data[3] or not 0x20000000 <= data[2] < data[2]+data[5] <= 0x20018000
            or data[6] != (7 if maintenance else 6)):
        raise ValueError("invalid code or data load")
    sp, reset = struct.unpack_from("<II", blob, code[1])
    values = {name: value[0] for name, value in symbols.items()}
    if (reset != header[4] or reset != values.get("Reset_Handler") or not reset & 1
            or not vector+vector_size <= reset-1 < vector+code[4]
            or sp != values.get("__stack_top") or sp % 8
            or not 0x20000000 <= values.get("__stack_bottom", 0) < sp <= 0x20018000):
        raise ValueError("invalid Thumb reset vector, entry or initial stack")
    check_map(blob, sections, names, symbols, code, data, layout(group, key, rtos, sram, maintenance),
              boot, maintenance)
    markers = {"__gatt_freertos": rtos, "__gatt_dle": key.endswith("-long"),
               "__fr26_radio": group == "fr26" and not boot, "__gatt_board_probe": not boot,
               "__gatt_mic1": group == "mic1", "__gatt_m4": group == "m4",
               "__gatt_event_wake": not boot, "__gatt_wearable_secure": group == "secure_gatt",
               "__probe_in_sram": sram and not boot, "__gatt_dual_role": False, "__gatt_ota": group == "secure_gatt",
               "__gatt_wearable_guest": False, "__gatt_ota_ab": False, "__gatt_signed_release": False}
    for name, expected in markers.items():
        if values.get(name) != (1 if expected else None):
            raise ValueError(f"unexpected ELF marker {name} for {group}/{key}")
    if group != "fr26":
        tool.inspect_image(blob, xip=not sram)
        return
    # The FR26 supervisor and its maintenance partition have distinct layouts.
    end = data[3]+data[4]
    if boot:
        if vector != 0x20002000 or end > 0x20007000 or sp != 0x20008000:
            raise ValueError("unexpected supervisor layout")
        return
    if maintenance:
        if (vector != values.get("__maintenance_start") or values.get("__maintenance_end") != 0x10060000
                or end > 0x10060000 or values.get("__fr26_stack_start") != 0x20007000
                or values.get("__fr26_stack_end") != 0x20018000 or values.get("__fr26_data_start") != data[2]):
            raise ValueError("wrong maintenance partition")
        identity = b"FR26-MAIN"
    else:
        if not sp <= vector < end <= 0x20018000:
            raise ValueError("wrong radio SRAM window")
        identity = b"FR26-RTOS" if rtos else b"FR26-GATT"
    if identity not in blob[code[1]:code[1]+code[4]]:
        raise ValueError("wrong FR26 profile identity")
