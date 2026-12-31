"""Opt-in, offline migration witness for the existing MH1902T and FR firmware."""
import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
from types import SimpleNamespace

from devices.scripts import firmware_budget as budget
from scripts import check_product as product, doctor
from scripts.arm_image import PLATFORMS

ROOT = product.ROOT
FW = ROOT / "devices/firmware"
MH = FW / "mh1902t-bringup"
BASE = ROOT / "scripts/probes/migration-baseline.json"
RUNTIME = BASE.with_name("migration-runtime.json")
BUILD = BASE.with_name("migration-build.json")
TASKS = BASE.with_name("migration-tasks.json")
UART = BASE.with_name("migration-uart.json")
PINS = BASE.with_name("migration-pins.json")
PINS_SHA256 = "4344d95f635dae4ff92c580c9f89da49358778de36b764939a921cc1ff927dfb"
PINS_LAYOUT_SHA256 = "2e0273862220304faff85d0ebd9b2804353f933e57ffada106d1bc2710f4349f"
EXTI = BASE.with_name("migration-exti.json")
EXTI_BASE = "852187f45e6066fc03d222aaa9abf2f1ba9465ad"
UART_SHA256 = "dc23eccc9040d27209c0078888b8fe76bbb666102e99784f286dc6387fda4c32"
STARTUP = "devices/runtimes/mh1902t-rt/src/lib.rs"
EXTI_STARTUP_SHA256 = "0bdd7f320d0da98a5640e49176b626a9d7d6356d0e39d3559fc14884ac697ce6"
TASK_BASE = "6742870c8632add72f09e7321ff5c6490d4c1793"
TASKS_SHA256 = "da822bf54e4ab8738958046c71f9e6a519e1e9f65315da4349aa63e1df4e57cc"
# Lock every measured section, segment and size delta independently of candidate collection.
UART_LAYOUT_SHA256 = "481e76777991a64c71c268eecdff8827ae22dbe29ac205fc2cb75e423f1a0c54"
UART_INPUTS = {
    *("devices/firmware/mh1902t-bringup/" + f for f in (
        "Cargo.toml", "Cargo.lock", "src/reference.rs", "src/serial.rs", "src/uart1.rs",
        "src/uart2.rs", "src/uart1_replay.rs", "src/uart2_replay.rs")),
    *("devices/runtimes/" + f for f in (
        "Cargo.toml", "Cargo.lock", "mh1902t-uart-irq/Cargo.toml", "mh1902t-uart-irq/src/lib.rs")),
    *("scripts/probes/uart-irq/" + f for f in ("Cargo.lock", "build.rs", "main.rs")),
    "scripts/uart_probe.py",
}
BUILD_SHA256 = "9761cb2e2ed8b885f9880b899cabedf0f90a7cc97f315de5ecb3402770715bea"
TASK_INPUTS = {
    *("devices/firmware/mh1902t-bringup/" + f for f in (
        "Cargo.toml", "Cargo.lock", "freertos/heartbeat.c", "src/lib.rs")),
    *("devices/runtimes/" + f for f in (
        "Cargo.toml", "Cargo.lock", "freertos/moteframe_freertos.h",
        "freertos-runtime/Cargo.toml", "freertos-runtime/src/lib.rs")),
    *("scripts/probes/freertos-task/" + f for f in (
        "Cargo.lock", "build.rs", "main.rs", "policy.c", "FreeRTOSConfig.h")),
    "scripts/runtime_probe.py",
}
TASK_PAYLOAD_CHANGES = {"mh1902t/sdk-reference/freertos/uart1", "mh1902t/sdk-replay/freertos/uart1+uart2"}
RUNTIME_SHA256 = "978403ee1b4a1375d256d405a7382dce0c4ff3feac63881b2ee757020e26790d"
BUILD_INPUTS = {
    *("devices/firmware/mh1902t-bringup/" + f for f in (
        "Cargo.toml", "Cargo.lock", "build.rs", "freertos/freestanding/stdlib.h", "freertos/freestanding/string.h")),
    *("devices/runtimes/" + f for f in (
        "Cargo.toml", "Cargo.lock", "freertos/Cargo.toml", "freertos/src/lib.rs", "freertos/src/verify.rs")),
}
BASE_SHA256 = "93e421e5bc9772265e146d64e34c8c48f2346e2b9e915006a79ad58369ee6897"
REVISION = "1fb3d1a2cc40c9e9e0b77cf986e0606eee05fa0a"
# Stage 0 is immutable. Only these named inputs and MH digests may differ.
RUNTIME_INPUTS = {
    *("devices/firmware/mh1902t-bringup/" + f for f in (
        "Cargo.toml", "Cargo.lock", "build.rs", "model.x", "reference.x",
        "src/reference.rs", "src/reference.s", "src/main.rs", "src/reset.s")),
    *("devices/runtimes/" + f for f in (
        "Cargo.toml", "Cargo.lock", "mh1902t-rt/Cargo.toml", "mh1902t-rt/src/lib.rs", "mh1902t-rt/sections.x")),
    *("examples/external-mh1902t/" + f for f in ("Cargo.toml", "Cargo.lock", "build.rs", "src/standalone.rs")),
}
PAYLOAD_CHANGES = {"mh1902t/sdk-reference/bare/uart2", "mh1902t/sdk-replay/bare/uart1",
                   "mh1902t/sdk-replay/freertos/uart1+uart2"}
PORTS = {"mh1902t": "ARM_CM3", **{c: "ARM_CM33_NTZ/non_secure" for c in ("fr8026d", "fr8029d", "fr8029dp")}}
FR = {
    ("fr8026d", "heartbeat"): (),
    ("fr8029d", "xip"): ("ble-gatt-xip",),
    ("fr8029d", "xip-event-dle"): ("ble-gatt-xip", "ble-gatt-event-driven", "ble-gatt-dle"),
    ("fr8029dp", "heartbeat"): (),
    ("fr8029dp", "ble-scan"): ("ble-scan",),
    ("fr8029dp", "ab-ota"): ("ab-ota",),
}
GUARDS = {
    "profile-required": ((), "MH1902T requires offline-model, sdk-reference or sdk-replay"),
    "profile-conflict": (("sdk-reference", "sdk-replay"), "conflicting MH1902T profiles"),
    "model-uart": (("offline-model", "uart2"), "optional peripherals require sdk-reference or sdk-replay"),
    "wrong-target": (("sdk-reference",), "MH1902T requires thumbv7m-none-eabi"),
    "kernel-required": (("sdk-reference", "freertos"), "set FREERTOS_KERNEL_DIR to FreeRTOS-Kernel V11.2.0"),
}
LINK = {"Reset": (), "Uart1Irq": ("uart1",), "Uart2Irq": ("uart2",), "start_scheduler": ("freertos",)}
REPLAY_FAULTS = {("uart1",): ((44, 44), (46, 0)), ("uart2",): ((88, 49), (94, 0)),
                 ("uart1", "uart2"): ((46, 0), (94, 0))}


@dataclass(frozen=True)
class Profile:
    chip: str
    mode: str
    runtime: str
    uarts: tuple[str, ...] = ()

    @property
    def key(self):
        return self.chip, self.mode, self.runtime, "+".join(self.uarts) or "off"

    @property
    def rtos(self):
        return self.runtime == "freertos"

    @property
    def features(self):
        selected = (self.mode,) if self.chip == "mh1902t" else FR[self.chip, self.mode]
        selected += self.uarts
        if self.rtos:
            selected += ("ble-gatt-freertos" if self.chip == "fr8029d" else "freertos",)
        return selected

    @property
    def expected_exits(self):
        if self.mode == "offline-model":
            return ["PASS 3", "FAIL INIT_DATA_ERROR"]
        if self.mode == "sdk-replay":
            faults = REPLAY_FAULTS.get(self.uarts, ())
            return ["REF 00", "REF 09", *(f"{fault} -> REF {code:02}" for fault, code in faults)]
        return []


def variants():
    for runtime in ("bare", "freertos"):
        yield Profile("mh1902t", "offline-model", runtime)
        for mode in ("sdk-reference", "sdk-replay"):
            for ports in product.UARTS:
                yield Profile("mh1902t", mode, runtime, ports)
        for chip, mode in FR:
            if runtime == "freertos" or mode in ("heartbeat", "xip"):
                yield Profile(chip, mode, runtime)


def expect_failure(result, message):
    # Neither a missing compiler nor an unrelated Cargo failure proves the gap.
    diagnostics = [line.strip().removeprefix("= note: ") for line in result.stderr.splitlines()]
    wrappers = ("error: failed to run custom build command for `mh1902t-bringup ",
                "error: failed to run custom build command for `bridge-probe ",
                "error: linking with `rust-lld` failed: exit status: 1",
                "error: could not compile `link-probe` ")
    causes = [s for s in diagnostics if s.startswith(("rust-lld: error:", "Error:", "error[", "error:"))
              and not s.startswith(wrappers)]
    if result.returncode != 101 or causes != [message]:
        raise ValueError(f"did not observe the required Cargo rejection: {message}")


def bridge_probe(work, env):
    """Link a standalone bin with an isolated copy of the host package and public test policy."""
    from elftools.elf.elffile import ELFFile

    fw = work / "probe"
    (fw / "src").mkdir(parents=True)
    # Include only the declared package files. No FR verifier, firmware build
    # script, parent workspace, implicit relative bridge or kernel submodule.
    runtime = ROOT / "devices/runtimes"
    for name in ("freertos/Cargo.toml", "freertos/moteframe_freertos.h",
                 "freertos/src/lib.rs", "freertos/src/verify.rs"):
        (work / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(runtime / name, work / name)
    workspace = (runtime / "Cargo.toml").read_text()
    (work / "Cargo.toml").write_text('[workspace]\nmembers=["freertos"]\n' + workspace[workspace.index("resolver ="):])
    (fw / "Cargo.toml").write_text(
        '[workspace]\n[package]\nname="bridge-probe"\nversion="0.0.0"\nedition="2024"\n'
        '[profile.release]\npanic="abort"\n'
        '[build-dependencies]\nmoteframe-firmware-build={version="=0.1.0",default-features=false,path="../freertos"}\n')
    (fw / "build.rs").write_text(
        'use moteframe_firmware_build::{Profile, build_mh1902t};\n'
        'fn main() -> Result<(), Box<dyn std::error::Error>> {\n'
        '    println!("cargo:rustc-link-arg-bin=bridge-probe=--entry=start_scheduler");\n'
        '    build_mh1902t("bridge-probe", "policy/task_adapter.c".as_ref(), Profile::Model)\n}\n')
    # These stubs are for an offline final link, never executed.
    (fw / "src/main.rs").write_text(
        '#![no_std]\n#![no_main]\n#[panic_handler]\nfn panic(_: &core::panic::PanicInfo) -> ! { loop {} }\n')
    for name in ("FreeRTOSConfig.h", "freestanding/stdlib.h", "freestanding/string.h", "heartbeat.c"):
        dest = fw / "policy" / ("task_adapter.c" if name == "heartbeat.c" else name)
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(MH / "freertos" / name, dest)
    # Put the definitions in the same translation unit as the declarations
    # so Clang checks the callback ABI, which an ELF symbol lookup cannot do.
    with (fw / "policy/task_adapter.c").open("a") as adapter:
        adapter.write("\nvoid heartbeat(void *context) { (void)context; for (;;) {} }\n")
        for name in ("KernelAssert", "SchedulerError", "StackOverflow"):
            adapter.write(f"_Noreturn void {name}(void) {{ for (;;) {{}} }}\n")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=fw, env=env, check=True, timeout=60)
    args = ["build", "--release", "--target", product.MH_TARGET, "--bin", "bridge-probe"]
    product.cargo(fw, env, *args)
    image = Path(env["CARGO_TARGET_DIR"]) / product.MH_TARGET / "release/bridge-probe"
    elf = ELFFile(io.BytesIO(image.read_bytes()))
    symbols = elf.get_section_by_name(".symtab")
    roots = {name: symbols.get_symbol_by_name(name) for name in
             ("start_scheduler", "vTaskStartScheduler", "xTaskCreateStatic", "xPortStartScheduler")}
    if (any(not entries or len(entries) != 1 or entries[0]["st_shndx"] == "SHN_UNDEF" for entries in roots.values())
            or elf["e_entry"] != roots["start_scheduler"][0]["st_value"]):
        raise ValueError("standalone FreeRTOS link lacks its scheduler")
    shadow = fw / "policy/moteframe_freertos.h"
    shutil.copyfile(work / "freertos" / shadow.name, shadow)
    result = subprocess.run(["cargo", *args, "--frozen"], cwd=fw, env=env, text=True, capture_output=True, timeout=120)
    expect_failure(result, 'Error: "shadowed FreeRTOS bridge"')


def rejections(work, env):
    """Deliberately try the old firmware as a dependency only in this disposable negative fixture."""
    (work / "src").mkdir(parents=True)
    (work / "Cargo.toml").write_text(
        '[workspace]\n[package]\nname="link-probe"\nversion="0.0.0"\nedition="2024"\n'
        '[dependencies]\nmh1902t-bringup={version="=0.1.0",default-features=false,path='
        + json.dumps(str(MH), ensure_ascii=False) + '}\n[profile.release]\npanic="abort"\n')
    (work / "src/main.rs").write_text(
        "#![no_std]\n#![no_main]\nextern crate mh1902t_bringup;\n"
        "#[panic_handler]\nfn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }\n")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=work, env=env, check=True, timeout=60)

    def build(options, target, environment, symbol=None):
        args = ["cargo", "rustc" if symbol else "check", "--frozen", "--release", "--target", target,
                "--features", ",".join("mh1902t-bringup/" + option for option in options)]
        if symbol:
            # Require the named definition in the final consumer link, without running it.
            args.extend(["--", "-Clink-arg=--fatal-warnings", "-Clink-arg=--entry=" + symbol])
        return subprocess.run(args, cwd=work, env=environment, text=True, capture_output=True, timeout=180)

    clean = env.copy()
    clean.pop("FREERTOS_KERNEL_DIR", None)
    for name, (options, reason) in GUARDS.items():
        target = product.TARGET if name == "wrong-target" else product.MH_TARGET
        expect_failure(build(options, target, clean), f'Error: "{reason}"')
        yield name
    for symbol, extra in LINK.items():
        result = build(("sdk-reference", *extra), product.MH_TARGET, env, symbol)
        expect_failure(result, f"rust-lld: error: cannot find entry symbol {symbol}; not setting start address")
        yield symbol
    bridge_probe(work / "isolated", env)
    yield "shadowed-bridge"


def normalize_tree(raw):
    """Keep the normal/build edge markers and lock identities, omitting machine paths."""
    def location(match):
        text = match[1]
        if text in ("proc-macro", "*") or re.fullmatch(
                r"https://github\.com/embassy-rs/trouble\?rev=[0-9a-f]{40}#[0-9a-f]{8}", text):
            return match[0]
        path = Path(text)
        if ".." in path.parts or not path.is_relative_to(ROOT):
            raise ValueError("unreviewed Cargo source")
        return "(" + path.relative_to(ROOT).as_posix() + ")"

    if not raw.strip():
        raise ValueError("missing target graph")
    return re.sub(r"\(([^()]*)\)", location, raw).splitlines()


def tree(chip, flags):
    args = ["cargo", "tree", "--frozen", "--manifest-path", str(FW / (chip + "-bringup") / "Cargo.toml"),
            "-p", chip + "-bringup", "--target", PLATFORMS[chip][0], "--features", ",".join(flags),
            "--edges", "normal,build", "--charset", "ascii", "--format", "{p}|{f}"]
    return normalize_tree(subprocess.check_output(args, cwd=ROOT, text=True, timeout=120))


def fr_build(chip, flags, directory):
    fw = FW / (chip + "-bringup")
    target = PLATFORMS[chip][0]
    if chip == "fr8029d":
        binary = "fr8029d-ble-adv"
        cmd = ["sh", str(fw / "build-radio.sh"), "--offline"]
    else:
        binary = ("fr8029dp-heartbeat" if chip == "fr8029dp" else
                  "fr8026d-freertos" if "freertos" in flags else "fr8026d-bare")
        cmd = ["cargo", "build", "--frozen", "--manifest-path", str(fw / "Cargo.toml"),
               "--bin", binary, "--release", "--target", target]
    # Keep defaults (notably FR8026D's I2C and JEDEC) identical to the recorded tree.
    subprocess.run(cmd + ["--features", ",".join(flags)], cwd=ROOT, check=True, timeout=600)
    return directory / target / "release" / binary


def mh_build(mh, profile, scratch):
    mode, rtos, options = profile.mode, profile.rtos, profile.uarts
    path = mh.build(mode, rtos, options)
    bad = mh.check_image(path, rtos, reference=mode != "offline-model", uart1="uart1" in options,
                         uart2="uart2" in options, verbose=False)
    if mode == "offline-model":
        if mh.simulate(path) != (0, [f"PASS {profile.runtime} 3"]):
            raise ValueError("failed MH1902T model startup")
        broken = scratch / "bad-init.elf"
        broken.write_bytes(bad)
        mh.require_init_rejection(mh.simulate(broken))
        return path, ["PASS 3", "FAIL INIT_DATA_ERROR"]
    if mode == "sdk-reference":
        mh.reference_layout(path.read_bytes(), False)
        return path, []
    blob = path.read_bytes()
    mh.run_replay(blob, 0, uart_only=not options)
    mh.run_replay(bad, 9, uart_only=not options)
    exits = ["REF 00", "REF 09"]
    # Keep initialization failure, isolated recovery and the other port's IRQ ledger observable.
    for fault, code in REPLAY_FAULTS.get(options, ()):
        if mh.run_replay(blob, code, fault, uart_only=False) != fault:
            raise ValueError("wrong injected selector")
        exits.append(f"{fault} -> REF {code:02}")
    return path, exits


def sha(data):
    return hashlib.sha256(data).hexdigest()


def task_layout(elf, profile):
    from scripts.delivery import image_identity

    chip = profile.chip
    table = elf.get_section_by_name(".symtab")
    symbols = {s.name: s for s in table.iter_symbols()}
    names = {"fr8026d": ("fr26_idle_stack", "fr26_heartbeat_stack"),
             "fr8029d": ("fr29_idle_task_stack", "fr29_ble_task_stack")}.get(chip, ("idle_stack", "heartbeat_stack"))
    tasks = names if profile.rtos else ()
    image_identity(elf, table, chip, PLATFORMS[chip][0], profile.runtime, tasks)
    budget.check_ram_sections(elf.iter_sections())
    if ("vPortSVCHandler_C" in symbols) != (bool(tasks) and chip != "mh1902t"):
        raise ValueError("unexpected CM33 port marker")
    tcbs = ("fr29_idle_task", "fr29_ble_task") if chip == "fr8029d" else ("idle_tcb", "heartbeat_tcb")
    control = [symbols[name]["st_size"] for name in tcbs if name in symbols]
    if tasks:
        budget.disjoint([(symbols[k]["st_value"], symbols[k]["st_size"]) for k in (*tasks, *tcbs)])
        for name in (*tasks, *tcbs):
            obj = symbols[name]
            section = elf.get_section(obj["st_shndx"])
            where = ".freertos_stacks" if chip == "fr8029d" and name in tasks else ".bss"
            if (section.name != where or obj["st_value"] % (8 if name in tasks else 4)
                    or not 0 <= obj["st_value"] - section["sh_addr"] <= section["sh_size"] - obj["st_size"]):
                raise ValueError(f"invalid task storage: {name}")
    return symbols, tasks, control


def capacities(chip, mode, symbols, data_start):
    if chip == "fr8029d":
        return symbols["__image_length"]["st_value"], symbols["__ram_limit"]["st_value"] - data_start
    if chip == "fr8029dp":
        return symbols["__image_capacity"]["st_value"], symbols["__data_capacity"]["st_value"]
    if chip == "fr8026d":
        return 12 * 1024, 10 * 1024
    # QEMU's MPS2 only backs 12 KiB above the reference start. The overlay is separate.
    size = {"offline-model": 64, "sdk-reference": 32, "sdk-replay": 12}[mode]
    return size * 1024, symbols["__stack_bottom"]["st_value"] - data_start


def check_overlay(segment, section):
    """Validate the MPS2 SSRAM execution window before checking the disjoint main image."""
    address, length = section["sh_addr"], section["sh_size"]
    if (address != 0x00100000 or not 0 < length <= 32768 or section["sh_type"] != "SHT_PROGBITS"
            or section["sh_flags"] & 7 != 6 or segment["p_flags"] != 5
            or segment["p_paddr"] != address or segment["p_vaddr"] != address
            or segment["p_offset"] != section["sh_offset"] or len(segment.data()) != length):
        raise ValueError("unexpected simulator mapping")
    budget.coverage((address, segment["p_memsz"], segment["p_filesz"]), [(address, length, True)])


def replay_ram(elf, symbols, tasks, split):
    sections = list(elf.iter_sections())
    segments = list(elf.iter_segments())
    overlays = [s for s in sections if s.name == ".sim"]
    if len(overlays) != int(split):
        raise ValueError("unexpected number of simulator overlays")
    if split:
        matched = [s for s in segments if s["p_type"] == "PT_LOAD" and s["p_vaddr"] == 0x00100000]
        if len(matched) != 1:
            raise ValueError("expected exactly one simulator segment")
        check_overlay(matched[0], overlays[0])
        # Leave no hole between the two physical banks in the approved address range.
        elf = SimpleNamespace(iter_sections=lambda: (s for s in sections if s is not overlays[0]),
                              iter_segments=lambda: (s for s in segments if s is not matched[0]))
    return budget.mapped_region(elf, 0x01001000, 0x01004000, 0x20000000, 0x20010000, symbols, tasks)


def memory(blob, profile):
    from elftools.elf.elffile import ELFFile

    chip, mode, rtos = profile.chip, profile.mode, profile.rtos
    elf = ELFFile(io.BytesIO(blob))
    symbols, tasks, control = task_layout(elf, profile)
    stacks = [symbols[name]["st_size"] for name in tasks]
    v = elf.get_section_by_name(".vectors")
    words = struct.unpack(f"<{v['sh_size']//4}I", v.data())
    bottom, top = (symbols[k]["st_value"] for k in ("__stack_bottom", "__stack_top"))
    if words[:2] != (top, elf.header.e_entry) or not words[1] & 1:
        raise ValueError("invalid initial stack or reset vector")
    if rtos:
        handlers = ("Svc", "PendSv", "SysTick") if chip == "mh1902t" else ("SVC_Handler", "PendSV_Handler", "SysTick_Handler")
        if any(words[i] != symbols[name]["st_value"] for i, name in zip((11, 14, 15), handlers)):
            raise ValueError("unexpected scheduler vector")
    data, bss = (elf.get_section_by_name(k) for k in (".data", ".bss"))
    static = bss["sh_addr"] + bss["sh_size"] - data["sh_addr"]
    loads = sorted((s["p_paddr"], s["p_vaddr"], s["p_filesz"], s["p_memsz"], s.data())
                   for s in elf.iter_segments() if s["p_type"] == "PT_LOAD" and s["p_filesz"])
    budget.disjoint([(addr, length) for addr, _, length, _, _ in loads])
    if not loads or any(len(payload) != size for _, _, size, _, payload in loads):
        raise ValueError("missing or truncated load image")
    load = sum(segment[2] for segment in loads)
    # The simulator may have a disjoint execution overlay. Never flatten address holes into Flash.
    if mode == "offline-model":
        ram = budget.mapped_region(elf, 0, 65536, 0x20000000, 0x20010000, symbols, tasks)
    elif mode == "ble-scan":
        ram = budget.mapped_region(elf, 0x20002000, 0x20006800, 0x20006800, 0x20008000, symbols, tasks)
    elif mode == "sdk-replay":
        ram = replay_ram(elf, symbols, tasks, bool(profile.uarts))
    else:
        checked = budget.measure(blob, chip, rtos)
        ram = checked["ram"]
        if (load, static) != (checked["load"], checked["static"]):
            raise ValueError("inconsistent firmware measurements")
    image_limit, static_limit = capacities(chip, mode, symbols, data["sh_addr"])
    sim = elf.get_section_by_name(".sim")
    return dict(load=load, static=static, ram=ram, msp=top-bottom, task_stacks=stacks, tcb=control,
                image_limit=image_limit, static_limit=static_limit, overlay=sim["sh_size"] if sim else 0,
                vectors=v["sh_size"], entry=f"0x{words[1]:08x}", msp_top=f"0x{top:08x}",
                segments=[f"0x{addr:08x} -> 0x{dst:08x} {n}/{mem}" for addr, dst, n, mem, _ in loads],
                sections=[f"{s.name} 0x{s['sh_addr']:08x} {s['sh_size']}" for s in elf.iter_sections()
                          if s["sh_flags"] & 2 and s["sh_size"]],
                payload_sha256=sha(b"".join(s[4] for s in loads)), elf_sha256=sha(blob))


def measure(mh, profile, scratch):
    chip, flags = profile.chip, profile.features
    graph = tree(chip, flags)
    if chip == "mh1902t":
        path, exits = mh_build(mh, profile, scratch)
    else:
        path, exits = fr_build(chip, flags, scratch / "target"), []
    record = memory(path.read_bytes(), profile)
    print("/".join(profile.key), path.name, "load", record["load"], "static", record["static"], flush=True)
    return dict(key=list(profile.key), binary=path.name, features=list(flags), target=PLATFORMS[chip][0],
                port=PORTS[chip] if profile.rtos else None, tree=graph, qemu=exits, **record)


def inputs():
    paths = [ROOT / "devices/runtimes/freertos" / name for name in ("moteframe_freertos.h", "verify.rs")]
    paths += [ROOT / "examples/external-mh1902t" / name for name in ("Cargo.toml", "Cargo.lock", "src/lib.rs")]
    for chip in PORTS:
        fw = FW / (chip + "-bringup")
        paths.extend(fw / name for name in ("Cargo.lock", "Cargo.toml", "build.rs", "freertos/FreeRTOSConfig.h"))
        links = ("model.x", "reference.x", "uart1_replay.x") if chip == "mh1902t" else ("link.x",)
        paths.extend(fw / name for name in links)
        paths.append(fw / ("freertos/fr29_freertos.c" if chip == "fr8029d" else "freertos/heartbeat.c"))
    paths.append(FW / "fr8029d-bringup/build-radio.sh")
    names = {p.relative_to(ROOT).as_posix() for p in paths} | RUNTIME_INPUTS | BUILD_INPUTS | TASK_INPUTS | UART_INPUTS
    return {name: sha((ROOT / name).read_bytes()) for name in sorted(names)}


def capture_identity():
    # Avoid the self-reference through the report and its reviewed resource lock.
    # The full, unfiltered fingerprint still guards the entire collection below.
    head, digest = product.fingerprint(exclude=("scripts/probes/migration-baseline.json",
                                                "scripts/probes/migration-runtime.json",
                                                "scripts/probes/migration-build.json",
                                                "scripts/probes/migration-tasks.json",
                                                "scripts/probes/migration-uart.json", "scripts/probes/migration-pins.json",
                                                "scripts/probes/migration-exti.json", "embedded-skills.lock.json"))
    return dict(head=head, source_sha256=digest, collector_sha256=sha(Path(__file__).read_bytes()))


def check_ram(row, profile):
    low, high, _ = budget.WINDOWS[profile.chip]
    if profile.mode == "ble-scan":
        low = 0x20006800
    sizes = {"static": row["static"], "msp": row["msp"]}
    if profile.chip == "fr8029d":
        sizes["reserved_diagnostics"] = 256
        if profile.rtos:
            sizes["task_stacks"] = sum(row["task_stacks"])
    ram = row["ram"]
    offsets = ram.get("offsets", {})
    if offsets.keys() != sizes.keys() or any(type(v) is not int for v in offsets.values()):
        raise ValueError("incomplete runtime reservations")
    gaps = budget.region(low, high, [(low + offsets[name], size) for name, size in sizes.items()])
    if ram != dict(gaps, offsets=offsets):
        raise ValueError("incorrect runtime RAM gaps")


def verify_resources(row, profile):
    chip, mode, rtos = profile.chip, profile.mode, profile.rtos
    tasks = [1024, 16384 if chip == "fr8029d" else 2048 if mode == "ble-scan" else 1024]
    msp = (1792 if rtos else 22272) if chip == "fr8029d" else 2048
    split = mode == "sdk-replay" and profile.uarts
    fields = ("load", "static", "msp", "image_limit", "static_limit", "overlay", "vectors")
    if (any(type(row[k]) is not int for k in fields)
            or row["task_stacks"] != (tasks if rtos else [])
            or row["tcb"] != ([76 if mode == "xip-event-dle" else 68] * 2 if rtos else [])
            or row["msp"] != msp or not 0 < row["static"] <= row["static_limit"]
            or not 0 < row["load"] - row["overlay"] <= row["image_limit"]
            or not (0 < row["overlay"] <= 32768 if split else row["overlay"] == 0)
            or any(not re.fullmatch("[0-9a-f]{64}", row[name]) for name in ("elf_sha256", "payload_sha256"))):
        raise ValueError(f"invalid image or RAM budget for {row['key']}")
    check_ram(row, profile)


def verify(report):
    keys = [tuple(row["key"]) for row in report["rows"]]
    profiles = {p.key: p for p in variants()}
    if Counter(keys) != Counter(profiles.keys()):
        raise ValueError("missing, duplicate or unsupported migration profile")
    bridge = "shadowed-bridge" if "devices/runtimes/freertos/Cargo.toml" in report["inputs"] else "relative-bridge"
    if Counter(report["rejections"]) != Counter([*GUARDS, *LINK, bridge]):
        raise ValueError("incomplete migration rejection set")
    capture = report["capture"]
    if (report["framework"] != REVISION or not re.fullmatch("[0-9a-f]{40}", capture["head"])
            or any(not re.fullmatch("[0-9a-f]{64}", capture[k]) for k in ("source_sha256", "collector_sha256"))):
        raise ValueError("unexpected framework anchor or capture identity")
    if report["kernel"] != doctor.KERNEL or report["profile"] != "release":
        raise ValueError("unexpected kernel or build profile")
    budget.tool_summary(report["tools"])
    if not report["inputs"] or any(not re.fullmatch("[0-9a-f]{64}", v) for v in report["inputs"].values()):
        raise ValueError("missing or invalid migration inputs")
    for key, row in zip(keys, report["rows"]):
        profile = profiles[key]
        verify_resources(row, profile)
        chip = profile.chip
        if (row["features"] != list(profile.features) or row["target"] != PLATFORMS[chip][0]
                or row["port"] != (PORTS[chip] if profile.rtos else None)
                or not row["tree"] or not row["tree"][0].startswith(chip + "-bringup ")
                or row["qemu"] != profile.expected_exits):
            raise ValueError(f"unexpected evidence for {key}")


def compare(reference, actual):
    verify(reference)
    verify(actual)
    # A later commit can still reproduce this snapshot. Check all observed inputs and outputs.
    for field in ("profile", "kernel", "tools", "inputs", "rejections"):
        if reference[field] != actual[field]:
            raise ValueError(f"migration baseline differs: {field}")
    expected = {tuple(row["key"]): row for row in reference["rows"]}
    drift = []
    for row in actual["rows"]:
        key = tuple(row["key"])
        before = expected[key]
        for name in sorted(before.keys() | row.keys()):
            if name not in row or name not in before or before[name] != row[name]:
                drift.append(f"{'/'.join(key)} {name}")
    if drift:
        raise ValueError("migration drift:\n" + "\n".join(drift))


def check_capture(reference, actual):
    for field in ("source_sha256", "collector_sha256"):
        if reference["capture"][field] != actual["capture"][field]:
            raise ValueError(f"local control differs from the reviewed sources: {field}")


def check_delta(source, delta, field, digest, inputs, *, payload=False, layout=False, head=REVISION):
    fields = {field, "capture", "inputs", "elf_sha256"}
    if payload:
        fields.add("payload_sha256")
    if layout:
        fields.add("layout")
    if (sha(source) != digest or set(delta) != fields or delta[field] != digest
            or set(delta["inputs"]) != inputs
            or set(delta["capture"]) != {"head", "source_sha256", "collector_sha256"}
            or delta["capture"]["head"] != head):
        raise ValueError("unreviewed migration inputs or anchor")


def apply_runtime_delta(base, delta):
    """Derive the strict runtime reference without replacing any FR or budget value."""
    check_delta(base, delta, "base_sha256", BASE_SHA256, RUNTIME_INPUTS, payload=True)
    result = json.loads(base)
    verify(result)
    mh = {"/".join(row["key"]): row for row in result["rows"] if row["key"][0] == "mh1902t"}
    if set(delta["elf_sha256"]) != mh.keys() or set(delta["payload_sha256"]) != PAYLOAD_CHANGES:
        raise ValueError("unexpected changed image set")
    result["capture"] = delta["capture"]
    result["inputs"].update(delta["inputs"])
    provider = "`-- mh1902t-rt v0.1.0 (devices/runtimes/mh1902t-rt)|"
    for key, row in mh.items():
        root, chip = row["tree"]
        row["tree"] = [root, chip.replace("`-- ", "|-- ", 1), provider, "[build-dependencies]", provider]
        for field in ("elf_sha256", "payload_sha256"):
            if key in delta[field]:
                digest = delta[field][key]
                if not re.fullmatch("[0-9a-f]{64}", digest) or digest == row[field]:
                    raise ValueError("invalid or redundant runtime digest")
                row[field] = digest
    verify(result)
    return result


def runtime_reference():
    return apply_runtime_delta(BASE.read_bytes(), json.loads(RUNTIME.read_bytes()))


def apply_build_delta(runtime, delta):
    """Allow one extra host edge and a changed string table digest, never new load bytes."""
    check_delta(runtime, delta, "runtime_sha256", RUNTIME_SHA256, BUILD_INPUTS)
    result = apply_runtime_delta(BASE.read_bytes(), json.loads(runtime))
    changed = {"/".join(row["key"]): row for row in result["rows"]
               if row["key"][0] == "mh1902t" and row["key"][2] == "freertos"}
    if set(delta["elf_sha256"]) != changed.keys():
        raise ValueError("unexpected host build image set")
    result["capture"] = delta["capture"]
    result["inputs"].update(delta["inputs"])
    result["rejections"][-1] = "shadowed-bridge"
    for key, row in changed.items():
        digest = delta["elf_sha256"][key]
        if not re.fullmatch("[0-9a-f]{64}", digest) or digest == row["elf_sha256"]:
            raise ValueError("invalid or redundant build digest")
        row["elf_sha256"] = digest
        row["tree"][-1] = row["tree"][-1].replace("`-- ", "|-- ", 1)
        row["tree"].append("`-- moteframe-firmware-build v0.1.0 (devices/runtimes/freertos)|")
    verify(result)
    return result


def build_reference():
    return apply_build_delta(RUNTIME.read_bytes(), json.loads(BUILD.read_bytes()))


def apply_task_delta(build, delta):
    """Permit one normal edge on MH FreeRTOS only. Preserve all limits and exit traces."""
    check_delta(build, delta, "build_sha256", BUILD_SHA256, TASK_INPUTS, payload=True, head=TASK_BASE)
    result = apply_build_delta(RUNTIME.read_bytes(), json.loads(build))
    changed = {"/".join(row["key"]): row for row in result["rows"]
               if row["key"][0] == "mh1902t" and row["key"][2] == "freertos"}
    if set(delta["elf_sha256"]) != changed.keys() or set(delta["payload_sha256"]) != TASK_PAYLOAD_CHANGES:
        raise ValueError("unexpected static task image set")
    result["capture"] = delta["capture"]
    result["inputs"].update(delta["inputs"])
    for key, row in changed.items():
        row["tree"][2] = row["tree"][2].replace("`-- ", "|-- ", 1)
        row["tree"].insert(3, "`-- moteframe-runtime-freertos v0.1.0 (devices/runtimes/freertos-runtime)|")
        for field in ("elf_sha256", "payload_sha256"):
            if key in delta[field]:
                digest = delta[field][key]
                if not re.fullmatch("[0-9a-f]{64}", digest) or digest == row[field]:
                    raise ValueError("invalid or redundant static task digest")
                row[field] = digest
    verify(result)
    return result


def task_reference():
    return apply_task_delta(BUILD.read_bytes(), json.loads(TASKS.read_bytes()))


def uart_tree(row):
    """Keep both existing chip and build edges. Only the IRQ crate forwards the extra chip edge."""
    root, chip, startup, *tail = row["tree"]
    features = row["key"][3].replace("+", ",")
    edge, indent = ("|-- ", "|   ") if row["key"][2] == "freertos" else ("`-- ", "    ")
    provider = "mh1902t-uart-irq v0.1.0 (devices/runtimes/mh1902t-uart-irq)|"
    return [root, chip, startup.replace("`-- ", "|-- ", 1), edge + provider + features,
            indent + chip.replace("|-- ", "`-- ", 1), *tail]


def apply_uart_delta(tasks, delta):
    """Change only the twelve IRQ-enabled reference and simulator images."""
    check_delta(tasks, delta, "tasks_sha256", TASKS_SHA256, UART_INPUTS, payload=True, layout=True, head=TASK_BASE)
    result = apply_task_delta(BUILD.read_bytes(), json.loads(tasks))
    return apply_irq_images(result, delta, UART_LAYOUT_SHA256, add_driver=True)


def apply_irq_images(result, delta, layout_digest, *, add_driver):
    changed = {"/".join(row["key"]): row for row in result["rows"]
               if row["key"][0] == "mh1902t" and row["key"][1] in ("sdk-reference", "sdk-replay")
               and row["key"][3] != "off"}
    layout = delta["layout"]
    if any(set(delta[field]) != changed.keys() for field in ("elf_sha256", "payload_sha256", "layout")):
        raise ValueError("unexpected UART image set")
    if sha(json.dumps(layout, sort_keys=True, separators=(",", ":")).encode()) != layout_digest:
        raise ValueError("unreviewed UART layout")
    result["capture"] = delta["capture"]
    result["inputs"].update(delta["inputs"])
    for key, row in changed.items():
        fields = {"load", "sections", "segments"}
        if row["key"][1] == "sdk-replay":
            fields.add("overlay")
        if set(layout[key]) != fields:
            raise ValueError("unexpected UART layout fields")
        if add_driver:
            row["tree"] = uart_tree(row)
        row.update(layout[key])
        for field in ("elf_sha256", "payload_sha256"):
            digest = delta[field][key]
            if not re.fullmatch("[0-9a-f]{64}", digest) or digest == row[field]:
                raise ValueError("invalid or redundant UART digest")
            row[field] = digest
    verify(result)
    return result


def uart_reference():
    return apply_uart_delta(TASKS.read_bytes(), json.loads(UART.read_bytes()))


def apply_pins_delta(uart, delta):
    """Account for the pre-existing GPIO change, measured before EXTI."""
    check_delta(uart, delta, "uart_sha256", UART_SHA256, set(), payload=True, layout=True, head=EXTI_BASE)
    result = apply_uart_delta(TASKS.read_bytes(), json.loads(uart))
    return apply_irq_images(result, delta, PINS_LAYOUT_SHA256, add_driver=False)


def pins_reference():
    return apply_pins_delta(UART.read_bytes(), json.loads(PINS.read_bytes()))


def apply_exti_delta(pins, delta):
    """An opt-in slot can change the template, never a default image."""
    check_delta(pins, delta, "pins_sha256", PINS_SHA256, {STARTUP}, head=EXTI_BASE)
    if delta["elf_sha256"] != {} or delta["inputs"][STARTUP] != EXTI_STARTUP_SHA256:
        raise ValueError("unexpected EXTI startup or image change")
    result = apply_pins_delta(UART.read_bytes(), json.loads(pins))
    result["capture"] = delta["capture"]
    result["inputs"].update(delta["inputs"])
    verify(result)
    return result


def exti_reference():
    return apply_exti_delta(PINS.read_bytes(), json.loads(EXTI.read_bytes()))


def check_local_reference(official, local):
    """Admit a relocated control from exactly the reviewed sources, never a new official baseline."""
    check_capture(official, local)
    # Only these fields varied on relocation. The subsequent fresh build must
    # match the local control exactly, including all of these fields.
    expected = {tuple(row["key"]): row for row in official["rows"]}
    rows = []
    verify(local)
    for row in local["rows"]:
        original = expected[tuple(row["key"])]
        variable = ["elf_sha256", "payload_sha256"]
        if row["key"][:2] == ["fr8029dp", "ble-scan"]:
            variable.extend(("load", "sections", "segments"))
        rows.append({**row, **{name: original[name] for name in variable}})
    compare(official, dict(local, rows=rows))


def collect():
    kernel = doctor.kernel_path()
    if not doctor.kernel(kernel):
        raise ValueError("prepare a clean local FreeRTOS-Kernel V11.2.0 checkout")
    before = product.fingerprint()
    capture = capture_identity()
    spec = importlib.util.spec_from_file_location("mh_checks", MH / "check.py")
    mh = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mh)
    with tempfile.TemporaryDirectory(prefix="mf-migration-") as folder:
        scratch = Path(folder).resolve()
        env = dict(CARGO_TARGET_DIR=str(scratch / "target"), CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0",
                   RUSTUP_TOOLCHAIN=subprocess.check_output(["rustup", "show", "active-toolchain"],
                                                           cwd=ROOT, text=True).split()[0],
                   FREERTOS_KERNEL_DIR=str(kernel), CARGO_TERM_COLOR="never", GIT_OPTIONAL_LOCKS="0")
        original = os.environ.copy()
        try:
            os.environ.update(env)
            product.mh_product(scratch / "external", os.environ.copy())
            failures = list(rejections(scratch / "negative", os.environ.copy()))
            report = dict(framework=REVISION, capture=capture, kernel=doctor.KERNEL, profile="release",
                          tools=budget.toolchain(), inputs=inputs(), rejections=failures,
                          rows=[measure(mh, profile, scratch) for profile in variants()])
        finally:
            for name in env:
                if name in original:
                    os.environ[name] = original[name]
                else:
                    os.environ.pop(name, None)
    if product.fingerprint() != before or not doctor.kernel(kernel):
        raise ValueError("migration inputs changed during collection")
    verify(report)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--record", type=Path, help="write a NEW candidate for review instead of comparing")
    mode.add_argument("--against", type=Path, help="repeat a local control made from the reviewed source bytes")
    args = parser.parse_args()
    if args.record:
        path = args.record.resolve()
        if path.exists() or args.record.is_symlink():
            raise FileExistsError("candidate output already exists")
        if path.is_relative_to(ROOT):
            raise ValueError("keep the candidate outside this checkout")
        report = collect()
        with path.open("x", encoding="utf-8") as output:
            json.dump(report, output, indent=2)
            output.write("\n")
        print("Migration candidate recorded for review")
        return
    reference = exti_reference()
    label = "Migration baseline (stage 0 + startup template + kernel builder + static tasks + UART IRQ + GPIO + optional EXTI2)"
    if args.against:
        local = json.loads(args.against.read_text())
        check_local_reference(reference, local)
        reference = local
        label = "Relocated local control"
    report = collect()
    if args.against:
        check_capture(reference, report)
    compare(reference, report)
    print(f"{label} matched: {len(report['rows'])} images, {len(report['rejections'])} rejections")


if __name__ == "__main__":
    main()
