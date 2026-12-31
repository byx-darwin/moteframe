"""Offline MH1902T checks. Execute only the model and explicit APB replay."""

import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parent
TARGET = "thumbv7m-none-eabi"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def cargo(action, *args, reject=None):
    result = subprocess.run(
        ["cargo", action, "--manifest-path", str(ROOT / "Cargo.toml"), "--frozen",
         "--target", TARGET, *([] if action == "tree" else ["--release"]), *args],
        cwd=ROOT, capture_output=True, text=True, check=False,
    )
    if reject:
        require(result.returncode and reject in result.stderr,
                f"Missing guard: {reject}\n{result.stderr}")
    else:
        require(result.returncode == 0, result.stderr)
    return result.stdout


RAM = 0x20000000
RAM_END = RAM + 64 * 1024
MIN_MSP = 2048


def read_symbols(data, sections):
    """Resolve values, sizes and defining sections from the unstripped ELF32."""
    symbols = {}
    for section in sections:
        if section[1] != 2:  # SHT_SYMTAB
            continue
        offset, size, link, _, _, step = section[4:]
        require(step == 16 and size % step == 0, "Invalid ELF32 symbol table")
        strings = sections[link]
        names = data[strings[4]:strings[4] + strings[5]]
        for pos in range(offset, offset + size, step):
            index, value, length, _, _, number = struct.unpack_from("<IIIBBH", data, pos)
            if index and number:
                name = names[index:names.index(b"\0", index)].decode()
                symbols[name] = (value, length, number)
    return symbols


def tables(data):
    require(data[:6] == b"\x7fELF\x01\x01" and struct.unpack_from("<H", data, 18)[0] == 40,
            "Expected ARM little-endian ELF32")
    entry, _, table = struct.unpack_from("<III", data, 24)
    stride, count = struct.unpack_from("<HH", data, 46)
    sections = [struct.unpack_from("<10I", data, table + i * stride) for i in range(count)]
    symbols = read_symbols(data, sections)
    return entry, sections, symbols


def check_image(image, freertos=False, *, reference=False, uart1=False, uart2=False, verbose=True):
    data = image.read_bytes()
    entry, sections, symbols = tables(data)
    base_address = 0x01001000 if reference else 0
    vector_count = 49 if reference else 16
    require({"__stack_top", "__stack_bottom", "INITIALIZED", "Reset"} <= symbols.keys(),
            "Missing model symbols")
    top = symbols["__stack_top"][0]
    bottom = symbols["__stack_bottom"][0]
    msp = top - bottom
    require(RAM <= bottom < top == RAM_END and bottom % 8 == 0 and msp >= MIN_MSP,
            f"Invalid MSP bounds or insufficient reserve ({msp} B)")
    load, end = 0, RAM
    vectors = None
    for section in sections:
        _, kind, flags, addr, offset, size = section[:6]
        if not flags & 2 or not size:
            continue
        if addr == base_address:
            vectors = struct.unpack_from(f"<{vector_count}I", data, offset)
            require(size == 4 * vector_count and vectors[:2] == (top, entry) and entry == symbols["Reset"][0]
                    and all(vectors[i] & 1 for i in (1, 3, 11, 14, 15)),
                    "Invalid exception vectors")
            fallback = "Unexpected" if reference else "ModelFault"
            core = {3: "HardFault", 11: "Svc", 14: "PendSv", 15: "SysTick"}
            for slot in range(2, 16):
                if slot in (7, 8, 9, 10, 13):
                    require(vectors[slot] == 0, f"Wrong vector: reserved {slot}")
                else:
                    handler = core.get(slot, fallback)
                    require(handler in symbols and vectors[slot] == symbols[handler][0] and vectors[slot] & 1,
                            f"Wrong vector: {handler} at {slot}")
            if reference:
                handlers = {9: "Timer0"}
                if uart1:
                    handlers[6] = "Uart1Irq"
                if uart2:
                    handlers[29] = "Uart2Irq"
                for irq in range(33):
                    handler = handlers.get(irq, "Unexpected")
                    require(handler in symbols and vectors[irq + 16] == symbols[handler][0]
                            and vectors[irq + 16] & 1,
                            f"Wrong external IRQ {irq}")
        if addr >= RAM:
            end = max(end, addr + size)
        if kind != 8:  # SHT_NOBITS has no load bytes
            load += size
    require(vectors and end <= bottom, "Missing vectors or static RAM overlaps MSP")
    require(("UART1_PORT" in symbols) == uart1 and ("Uart1Irq" in symbols) == uart1,
            "Unexpected UART1 handler or queues")
    require(("UART2_PORT" in symbols) == uart2 and ("Uart2Irq" in symbols) == uart2,
            "Unexpected UART2 handler or queues")
    tasks = []
    for name in ("idle_stack", "heartbeat_stack"):
        require((name in symbols) == freertos, f"Unexpected stack layout for {name}")
        if freertos:
            start, size, number = symbols[name]
            require(sections[number][1] == 8 and RAM <= start < start + size <= end
                    and start % 8 == 0 and size >= 1024, f"Invalid {name} reserve")
            tasks.append((start, start + size))
    tasks.sort()
    require(not tasks or tasks[0][1] <= tasks[1][0], "Overlapping task stacks")

    address, length, number = symbols["INITIALIZED"]
    _, kind, _, base, offset, size = sections[number][:6]
    require(kind == 1 and RAM <= base <= address and length == 4 and address + 4 <= base + size,
            "Missing initialized data probe")
    cookie = offset + address - base
    require(struct.unpack_from("<I", data, cookie)[0] == 0x19020001, "Unexpected startup cookie")
    if verbose:
        print(f"{image.name}: load={load} B static={end - RAM} B MSP={msp} B"
              f" task stacks={sum(b - a for a, b in tasks)} B sha256={hashlib.sha256(data).hexdigest()}")
    broken = bytearray(data)
    broken[cookie] ^= 1
    return broken


def simulate(image, *extra):
    result = subprocess.run(
        ["qemu-system-arm", "-M", "mps2-an385", "-nographic", "-monitor", "none",
         "-serial", "none", "-no-reboot", "-icount", "shift=0,align=off,sleep=off", "-semihosting", "-kernel", str(image), *extra],
        capture_output=True, timeout=15, check=False,
    )
    return result.returncode, (result.stdout + result.stderr).decode(errors="replace").splitlines()


def require_init_rejection(result):
    status, lines = result
    require(status == 1 and lines == ["FAIL INIT_DATA_ERROR"],
            f"Expected only INIT_DATA_ERROR, got {status}, {lines}")


BINARIES = {"offline-model": "mh1902t-model", "sdk-reference": "mh1902t-reference",
            "sdk-replay": "mh1902t-replay"}


SERVICES = ("resources", "logging", "diagnostics")
OPTIONS = ("i2c", "spi", "pwm", "watchdog", "adc")


def build(profile, freertos, options=()):
    binary = BINARIES[profile]
    features = ["--features", ",".join((profile, *options)) + (",freertos" if freertos else "")]
    tree = cargo("tree", *features, "--edges", "normal", "--prefix", "none", "--format", "{p}")
    expected = ["mh1902t-bringup", "mh1902t-chip"]
    if "spi" in options:
        expected.append("embedded-hal")
    if "i2c" in options:
        expected.append("moteframe-i2c")
    expected.append("mh1902t-rt")
    if "uart1" in options or "uart2" in options:
        expected.extend(["mh1902t-uart-irq", "mh1902t-chip"])
    if freertos:
        expected.append("moteframe-runtime-freertos")
    if any(feature in options for feature in SERVICES):
        expected.append("moteframe-services")
    require([line.split()[0] for line in tree.splitlines()] == expected, "Unexpected target dependency graph")
    host = cargo("tree", *features, "--edges", "build", "--prefix", "none", "--format", "{p}")
    runtimes = ROOT.parents[1] / "runtimes"
    builders = [tree.splitlines()[0], f"mh1902t-rt v0.1.0 ({runtimes}/mh1902t-rt)"]
    if freertos:
        builders.append(f"moteframe-firmware-build v0.1.0 ({runtimes}/freertos)")
    require(host.splitlines() == builders, "Unexpected MH1902T build dependencies")
    cargo("clippy", *features, "--", "-D", "warnings")
    output = cargo("build", *features, "--message-format=json-render-diagnostics")
    images = [item["executable"] for item in map(json.loads, output.splitlines())
              if item.get("executable") and item["target"]["name"] == binary]
    require(len(images) == 1, "Expected exactly one matching executable")
    return Path(images[0])


def run_profile(freertos):
    name = "freertos" if freertos else "bare"
    image = build("offline-model", freertos)
    print(name, end=" ")
    broken = check_image(image, freertos)
    status, lines = simulate(image)
    require(status == 0 and lines == [f"PASS {name} 3"],
            f"Failed {name} in QEMU: {lines}")
    with tempfile.TemporaryDirectory() as directory:
        corrupt = Path(directory) / "bad-init.elf"
        corrupt.write_bytes(broken)
        require_init_rejection(simulate(corrupt))
    print(f"PASS {name} 3, corrupted startup data rejected")


def reference_layout(data, replay):
    """Check the LMA of every load segment as well as the VMA and ELF symbols."""
    _, sections, symbols = tables(data)
    start = 0x01001000
    require(("REPLAY_CASE" in symbols) == replay, "Wrong reference/replay binary")
    require(symbols["ReferenceVectors"][0] == start, "Wrong reference VTOR")
    split = replay and ("UART1_PORT" in symbols or "UART2_PORT" in symbols)
    require(("__sim_start" in symbols) == split and ("__sim_end" in symbols) == split,
            "Simulator overlay is exclusive to interrupt UART replay")
    if split:
        require(symbols["Reset"][0] == start + 197, "Moved replay reset entry")
    overlay = False
    position = struct.unpack_from("<I", data, 28)[0]
    stride, count = struct.unpack_from("<HH", data, 42)
    vector = None
    for i in range(count):
        kind, offset, vma, lma, size, memory, flags, _ = struct.unpack_from("<8I", data, position + i * stride)
        if kind != 1:
            continue
        require(size <= memory and offset + size <= len(data), "Invalid load size")
        if split and vma == 0x0010_0000:
            require(not overlay and vma == lma == symbols["__sim_start"][0]
                    and 0 < size == memory <= 32768 and vma + size == symbols["__sim_end"][0]
                    and flags == 5,
                    "Invalid simulator execution region")
            overlay = True
            continue
        if size:
            require(start <= lma < lma + size <= start + 32768, "Reserved or oversized load")
            if replay:
                require(lma + size <= 0x01004000, "Replay exceeds MPS2 block RAM")
        if vma < RAM:
            require(vma == lma and start <= vma < vma + memory <= start + 32768,
                    "Invalid execution region")
        else:
            require(vma + memory <= symbols["__stack_bottom"][0], "Invalid RAM region")
            if size:
                require(lma == symbols["__data_load"][0] and vma == symbols["__data_start"][0]
                        and vma + size == symbols["__data_end"][0], "Invalid data load")
        if vma == start:
            require(size >= 196, "Truncated vector table")
            vector = data[offset:offset + 8]
    require(overlay == split, "Missing simulator execution region")
    require(vector is not None, "Missing boot segment")
    return vector


def rollback_line(fault, code, symbols):
    """Exact post-fault register ledger, independent of firmware readback faults."""
    cleanup = {12: 0x0202, 16: 0x1000, 19: 0x1000, 20: 0x0808, 21: 0x0808,
               22: 0x1000, 23: 0x2020, 24: 0x0202, 25: 0x0101, 26: 0x0404,
               29: 0x0202, 30: 0x80040000, 31: 0x0202, 32: 0x0202, 33: 0x0808,
               34: 0x80020000}
    wdt = fault in (14, 16, 19, 20, 21, 22, 23, 24, 30)
    pwm = wdt or fault in (13, 27, 33)
    adc = pwm or fault in (15, 26)
    spi = adc or fault in (12, 18, 28, 29, 31, 34)
    words = (
        code, cleanup.get(fault, 0) | (0x4000 if "UART1_PORT" in symbols else 0)
        | (0x8000 if "UART2_PORT" in symbols else 0),
        int(fault == 25), int(fault in (24, 30, 31, 32)), 8 if spi and "SPI_SAMPLE" in symbols else 0,
        0x5e if fault == 26 else 0x11e if adc and "ADC_SAMPLE" in symbols else 0,
        15 if fault in (20, 21, 30, 33) else 0,
        int(pwm) + int((wdt and fault != 30) or fault in (27, 33)),
        2 if fault == 21 else 1,
        0xffff_fef0 if fault in (23, 30) else 0xffff_fdf0 if pwm else 0xffff_fff0,
        16 if pwm and fault != 30 else 0, 0, int(fault in (16, 19)),
        72_000_000 if wdt and fault != 22 else 0, int(fault == 16),
        3, 3 if fault == 16 else 0,
    )
    return "".join(f"{value:08x}" for value in words)


def uart1_line(fault, code, dual=False):
    """IRQ6 ledger: resets, IRQs, IER, NVIC, mux, gate, RX reads/count/value,
    TX writes/value, first cause, recoveries, cleanup flags and RX FIFO residue."""
    mux = 0xffff_f0ff
    if code in (9, 40):
        words = (0, 0, 0, 0, 0xffff_ffff, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    elif dual and fault in (90, 91):
        words = (1, 0, 0, 0, mux, 2, 0, 0, 0, 0, 0, 0, 0, 0xc080 if fault == 91 else 0x4000)
    elif fault in (5, 11, 12, 14, 54, 60):
        # No peer handshake. Disable interrupts but hold mux and clock until reset.
        words = (1, 0, 0, 0, mux, 2, 0, 0, 0, 0, 0, 0, 0, (0x4202 if fault == 12 else 0x4000) | (0x8000 if dual else 0))
    elif fault == 53:
        words = (1, 10, 5, 64, mux, 2, 120, 120, 0x75767778, 0, 0, 0, 0, 0)
    elif fault in (44, 45):
        dirty = fault == 45
        words = (1, 0, 0, 0, mux if dirty else 0xffff_ffff, 0, 0, 0, 0, 0, 0,
                 int.from_bytes(b"DIVR", "little"), 0,
                 0x4040 if dirty else 0)
    elif fault == 56:
        words = (1, 0, 5, 0, mux, 2, 0, 0, 0, 0, 0, 0, 0, 0x80004040)
    elif fault in (50, 51, 58, 59):
        retry = int(fault == 51)
        words = (2, 1 + retry, 0, 0, mux, 2, 0, 0, 0, 0, 0, 0x108, retry, 0x4040)
    else:
        if dual and fault in (94, 95, 97, 104):
            fault = 0  # UART2-only injection. Demand a clean UART1 trace.
        cause = {0: 0, 46: 0x108, 47: 0x200, 48: 0x302, 49: 0x400, 52: 0x108,
                 55: 0x108, 57: 0x302}[fault]
        retry = int(cause != 0)
        # The first THR write before a timeout is uncertain. No replay of it
        # or of the queued second byte may reach the clean transfer.
        words = (1 + retry, 9 if fault == 47 else 4 + retry, 5, 64, mux, 2,
                 66 if fault == 47 else 2, 2, 0x3132, 3 if fault == 49 else 2,
                 0xaa1122 if fault == 49 else 0x1122, cause, retry, 0)
    words += (int(fault in (51, 58, 59, 60)),)
    return "".join(f"{word:08x}" for word in words)


UART2_FAULTS = range(88, 111)


def uart2_cases(symbols):
    """Required fault selectors for this UART2 image, excluding common startup checks."""
    require("UART2_PORT" in symbols, "Missing UART2 replay observations")
    if "UART1_MONITOR_STOP" in symbols:
        return (61,)
    if "UART1_PORT" in symbols:
        return (11, 12, 14, 90, 91) if "SHUTDOWNS" in symbols else (46, 47, 49, 94, 95, 97, 104)
    return (5, *UART2_FAULTS)


def uart2_line(fault, code, dual):
    """IRQ29 ledger, plus delayed reads, receiver busy, uncertain masks and shutdown trace."""
    initial, mux = 0x2aba_a5a5, 0xea8a_a5a5
    nvic = 1 << 29
    peer = 0x4000 if dual else 0
    stops = 0
    if code in (9, 40):
        words = (0, 0, 0, 0, initial, *([0] * 10))
    elif fault in (88, 89, 90, 91, 92, 109):
        dirty = fault in (91, 109)
        tag = {88: b"GATE", 89: b"PMUX", 90: b"DIVR", 91: b"DIVR",
               92: b"DLAB", 109: b"LS18"}[fault]
        words = (int(fault >= 90), 0, 0, 0, mux if dirty else initial, 0, *([0] * 5),
                 int.from_bytes(tag, "little"), 0,
                 peer | (0x8080 if dirty else 0), 0)
        stops = 29 if dirty else 0
    elif fault in (5, 11, 12, 14, 101):
        words = (1, 0, 0, 0, mux, 4, *([0] * 7), peer | (0x8202 if fault == 12 else 0x8000), 0)
        stops = 29
    elif fault in (98, 99, 103, 106, 107, 108, 110):
        words = (1 if fault == 106 else 2, 1 + int(fault == 99), 0, 0,
                 mux ^ (1 << 30) if fault == 106 else mux, 4, *([0] * 5), 0x108,
                 int(fault in (99, 107)), 0x8000 if fault == 107 else 0x8080,
                 int(fault in (99, 103, 106)))
        stops = 29
    elif fault == 104:
        words = (1, 21, 5, nvic, mux, 4, 244, 244, 0xf1f2f3f4, 0, 0, 0, 0, 0, 0)
    else:
        cause = {0: 0, 46: 0, 47: 0, 49: 0, 61: 0, 93: 0, 94: 0x108, 95: 0x200,
                 96: 0x302, 97: 0x400, 100: 0x108, 102: 0x108, 105: 0x302}[fault]
        retry = int(cause != 0)
        words = (1 + retry, 9 if fault == 95 else 4 + retry, 5, nvic, mux, 4,
                 66 if fault == 95 else 2, 2, 0xd1d2, 3 if fault == 97 else 2,
                 0xab81fe if fault == 97 else 0x81fe, cause, retry, 0, 0)
    if dual and code not in (0, 9, 40):
        stops = (stops << 8) | 6
    words += (31 if fault == 93 else 0, int(fault == 108), int(fault == 110), stops, fault)
    return "".join(f"{word:08x}" for word in words)


def run_replay(data, expected, fault=0, *, uart_only=True, monitor=None):
    """MPS2 maps 16 KiB at 0x01000000. Bootstrap from two vector words at zero."""
    vector = reference_layout(data, True)
    _, sections, symbols = tables(data)
    if "UART2_PORT" in symbols or fault >= UART2_FAULTS.start:
        startup = (fault == 0 and expected in (0, 9)) or (fault == 40 and expected == 40)
        require(startup or fault in uart2_cases(symbols),
                f"Unknown UART2 replay case {fault} for this configuration")
    require(symbols["__data_load"][0] + symbols["__data_end"][0] - RAM <= 0x01004000,
            "Replay exceeds MPS2 block RAM")
    blob = bytearray(data)
    address, length, index = symbols["REPLAY_CASE"]
    base, offset = sections[index][3:5]
    pos = offset + address - base
    require(length == 4 and struct.unpack_from("<I", blob, pos)[0] == 0x19021000,
            "Unexpected fault selector")
    blob[pos] = fault
    with tempfile.TemporaryDirectory() as directory:
        image = Path(directory) / "replay.elf"
        image.write_bytes(blob)
        boot = Path(directory) / "vectors.bin"
        boot.write_bytes(vector)
        # Seed a BSS word before Reset. A skipped clear must be detectable.
        result = simulate(image, "-device", f"loader,file={boot},addr=0,force-raw=on",
                          "-device", f"loader,addr={symbols['TIMER_EVENTS'][0]},data=1,data-len=4")
        lines = [f"REF {expected:02}"]
        if uart_only:
            # Startup marker, periodic dots, RBR reads, accepted RX bytes.
            marker = int(expected not in (9, 10, 12, 13, 14, 40) and fault != 2)
            dots = {0: 3, 3: 3, 7: 1, 9: 3, 35: 3, 36: 3, 37: 1, 42: 3}.get(fault, 0)
            if expected in (9, 10, 17):
                dots = 0
            reads = int(fault in (35, 42, 43))
            error = {5: 0x02, 35: 0x18, 36: 0x02, 43: 0x18}.get(fault, 0)
            lines.insert(0, f"UART {marker} {dots} {reads} {int(fault == 42)} {error:02x}")
        if 11 <= fault <= 34:
            require("SHUTDOWNS" in symbols, "Missing rollback observations")
            lines.insert(0, rollback_line(fault, expected, symbols))
        if "UART2_PORT" in symbols:
            lines.insert(0, uart2_line(fault, expected, "UART1_PORT" in symbols))
        if monitor is not None:
            stream, ledger = monitor
            require("UART1_MONITOR_STOP" in symbols and not uart_only,
                    "Missing receive-only firmware")
            lines[:0] = [stream.hex(), "".join(f"{word:08x}" for word in ledger)]
        elif "UART1_PORT" in symbols:
            lines.insert(0, uart1_line(fault, expected, "UART2_PORT" in symbols))
        require(result == (int(expected != 0), lines),
                f"Replay case {fault}: expected {lines}, got {result}")
        # The UART2 ledger also confirms this byte on the simulated target.
        return blob[pos]


def run_reference(freertos, options=()):
    name = "freertos" if freertos else "bare"
    for profile in ("sdk-reference", "sdk-replay"):
        image = build(profile, freertos, options)
        print(",".join((profile, *options)), name, end=" ")
        damaged = check_image(image, freertos, reference=True, uart1="uart1" in options,
                              uart2="uart2" in options)
        data = image.read_bytes()
        reference_layout(data, profile == "sdk-replay")
        if profile == "sdk-replay":
            uart_only = not set(options).intersection((*OPTIONS, "uart1", "uart2"))
            run_replay(data, 0, uart_only=uart_only)
            run_replay(damaged, 9, uart_only=uart_only)
            if "resources" in options:
                run_replay(data, 40, 40, uart_only=uart_only)
            serial = ", IRQ6 RX/TX" if "uart1" in options else ""
            if "uart2" in options:
                serial += ", IRQ29 RX/TX"
            print(f"PASS {name} reference handoff, IRQ9{serial}, three beats and bad init rejection")


if __name__ == "__main__":
    cargo("build", reject="requires offline-model")
    cargo("build", "--features", "freertos", reject="requires offline-model")
    cargo("build", "--features", "offline-model,sdk-reference", reject="conflicting MH1902T profiles")
    cargo("build", "--features", "sdk-reference,sdk-replay", reject="conflicting MH1902T profiles")
    cargo("build", "--features", "offline-model,i2c", reject="optional peripherals require")
    for rtos in (False, True):
        run_profile(rtos)
        run_reference(rtos)
        # Verify the recorder and ownership rejection in both schedulers.
        run_reference(rtos, SERVICES)
        run_reference(rtos, ("uart1",))
        run_reference(rtos, ("uart1", *SERVICES))
        run_reference(rtos, ("uart1", *OPTIONS, *SERVICES))
        run_reference(rtos, ("uart2",))
        run_reference(rtos, ("uart2", *SERVICES))
        run_reference(rtos, ("uart2", *OPTIONS, *SERVICES))
        run_reference(rtos, ("uart1", "uart2"))
        run_reference(rtos, ("uart1", "uart2", *OPTIONS, *SERVICES))
        run_reference(rtos, OPTIONS + SERVICES)
        for opts in [*((f,) for f in OPTIONS), OPTIONS]:
            run_reference(rtos, opts)
