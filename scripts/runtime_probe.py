"""Link an external static-task consumer and run its Cortex-M3 model offline."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from devices.scripts.firmware_budget import disjoint
from scripts import arm_image, check_product, doctor

ROOT = check_product.ROOT
SOURCE = ROOT / "scripts/probes/freertos-task"
RUNTIMES = ROOT / "devices/runtimes"
TARGET = check_product.MH_TARGET
PASS = "PASS freertos-task rollover delay timeout IRQ6 rejected notified"


def prepare(work):
    # The consumer needs only the three public packages and its own policy.
    def dependency(name):
        path = json.dumps(str(RUNTIMES / name), ensure_ascii=False)
        return f'{{path={path}, version="=0.1.0", default-features=false}}'

    (work / "Cargo.toml").write_text(f"""[workspace]
[package]
name = "freertos-task"
version = "0.0.0"
edition = "2024"

[dependencies]
mh1902t-rt = {dependency("mh1902t-rt")}
moteframe-runtime-freertos = {dependency("freertos-runtime")}

[build-dependencies]
mh1902t-rt = {dependency("mh1902t-rt")}
moteframe-firmware-build = {dependency("freertos")}

[profile.release]
opt-level = "s"
codegen-units = 1
lto = true
panic = "abort"

[lints.clippy]
undocumented_unsafe_blocks = "deny"
""")
    (work / "src").mkdir()
    (work / "policy/freestanding").mkdir(parents=True)
    for name in ("Cargo.lock", "build.rs", "src/main.rs", "policy/policy.c", "policy/FreeRTOSConfig.h"):
        shutil.copyfile(SOURCE / Path(name).name, work / name)
    headers = work / "policy/freestanding"
    (headers / "stdlib.h").write_text("#include <stddef.h>\n")
    (headers / "string.h").write_text("#include <stddef.h>\nvoid *memset(void *, int, size_t);\n")


def build(work):
    env = dict(os.environ, CARGO_TARGET_DIR=str(work / "target"), RUSTUP_AUTO_INSTALL="0",
               CARGO_NET_OFFLINE="true", FREERTOS_KERNEL_DIR=str(doctor.kernel_path()),
               RUSTUP_TOOLCHAIN=doctor.output("rustup", "show", "active-toolchain").split()[0])

    def cargo(action, *args):
        result = subprocess.run(["cargo", action, *args], cwd=work, env=env, capture_output=True,
                                text=True, timeout=180)
        if result.returncode:
            raise ValueError(f"static-task consumer cargo {action} failed (status {result.returncode})")
        return result.stdout

    cargo("fmt", "--", "--check")
    for edges, name, path in (("normal", "moteframe-runtime-freertos", "freertos-runtime"),
                              ("build", "moteframe-firmware-build", "freertos")):
        tree = cargo("tree", "--frozen", "--target", TARGET, "--edges", edges,
                     "--prefix", "none", "--format", "{p}|{f}")
        if tree.splitlines() != [f"freertos-task v0.0.0 ({work})|",
                                 f"mh1902t-rt v0.1.0 ({RUNTIMES}/mh1902t-rt)|",
                                 f"{name} v0.1.0 ({RUNTIMES}/{path})|"]:
            raise ValueError(f"unexpected {edges} graph for the static-task consumer")
    args = ["--frozen", "--release", "--target", TARGET, "--bin", "freertos-task"]
    cargo("clippy", *args, "--", "-D", "warnings")
    cargo("build", *args)
    return work / "target" / TARGET / "release/freertos-task"


def check_image(model, data):
    """Check the final load, scheduler, vector ownership and static task storage."""
    header = arm_image.arm_header(data)
    entry, sections, symbols = model.tables(data)
    values = {name: value for name, (value, _, _) in symbols.items()}
    attrs, = [s for s in sections if s[1] == 0x70000003]  # SHT_ARM_ATTRIBUTES
    arm_image.arm_attributes(data[attrs[4]:attrs[4]+attrs[5]], "mh1902t", header[7], TARGET)
    allocated = [s for s in sections if s[2] & 2 and s[5]]
    vectors, text, initialized, zero = allocated
    if (vectors[5] != 196 or values["ReferenceVectors"] != 0 or values["Reset"] != entry
            or values["__stack_top"] != model.RAM_END or values["__stack_bottom"] != model.RAM_END - 2048):
        raise ValueError("wrong Cortex-M3 vector table, entry or MSP")
    check_product.check_startup_vectors(struct.unpack_from("<49I", data, vectors[4]), values, ("uart1",))
    required = {"xTaskCreateStatic", "vTaskStartScheduler", "xPortStartScheduler", "vTaskDelay",
                "xTaskGetTickCount", "moteframe_take_notification", "moteframe_give_from_isr", "worker"}
    forbidden = {"malloc", "calloc", "realloc", "free", "pvPortMalloc", "vPortFree", "xTaskCreate",
                 "vTaskDelete", "vPortSVCHandler_C", "Timer0"}
    if not required <= symbols.keys() or forbidden & symbols.keys() or any("__rust_alloc" in n for n in symbols):
        raise ValueError("missing or unexpected task runtime symbols")

    # Match all four PT_LOAD mappings against the startup and linker policy.
    base, end = values["__bss_start"], values["__bss_end"]
    if (vectors[3] != 0 or text[3] != 196 or initialized[3] != model.RAM or zero[3] != base
            or initialized[3] != values["__data_start"] or initialized[3] + initialized[5] != values["__data_end"]
            or zero[3] + zero[5] != end or not values["__data_end"] <= base < end <= values["__stack_bottom"]
            or [s[1] for s in allocated] != [1, 1, 1, 8]):
        raise ValueError("invalid model image sections")
    loads = []
    for i in range(header[10]):
        kind, offset, dst, addr, size, memory, flags, _ = struct.unpack_from("<8I", data, header[5] + i * header[9])
        if kind == 1:
            loads.append((offset, dst, addr, size, memory, flags))
    expected = [(s[4], s[3], addr, 0 if s is zero else s[5], s[5], flags)
                for s, addr, flags in zip(allocated, (0, 196, values["__data_load"], base), (4, 5, 6, 6))]
    if loads != expected or any(offset + size > len(data) or (size and addr + size > 65536)
                                for offset, _, addr, size, _, _ in loads):
        raise ValueError("invalid model load")
    disjoint([(addr, size) for _, _, addr, size, _, _ in loads])
    if {name for name in symbols if name.endswith(("_stack", "_tcb"))} != {
            "idle_stack", "worker_stack", "idle_tcb", "worker_tcb"}:
        raise ValueError("unexpected static task storage")
    storage = []
    for name, expected in (("idle_stack", 1024), ("worker_stack", 1024), ("idle_tcb", 76), ("worker_tcb", 76),
                           ("task", 4), ("EVENT", 4)):
        start, length, section = symbols[name]
        align = 8 if name.endswith("_stack") else 4
        if (length != expected or start % align or sections[section] is not zero
                or not base <= start < start + length <= end):
            raise ValueError(f"wrong static storage: {name}")
        storage.append((start, length))
    disjoint(storage)
    start, length, section = symbols["COOKIE"]
    addr, offset, size = initialized[3:6]
    cookie = offset + start - addr
    if (sections[section] is not initialized or length != 4 or not addr <= start <= addr + size - 4
            or struct.unpack_from("<I", data, cookie)[0] != 0x1902):
        raise ValueError("missing startup cookie")
    return values["EVENT"], cookie, sum(s[3] for s in loads), end - model.RAM


def main():
    # Reuse only the host-side ELF reader and QEMU runner. No firmware input
    # is read from the reference application by this independent Cargo build.
    spec = importlib.util.spec_from_file_location("model", ROOT / "devices/firmware/mh1902t-bringup/check.py")
    model = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(model)
    with tempfile.TemporaryDirectory(prefix="mf-freertos-task-") as tmp:
        work = Path(tmp).resolve()
        prepare(work)
        image = build(work)
        data = image.read_bytes()
        event, cookie, load, static = check_image(model, data)
        # Poison the BSS word to make skipped clearing observable on a zero-filled model.
        result = model.simulate(image, "-device", f"loader,addr={event},data=1,data-len=4")
        if result != (0, [PASS]):
            raise ValueError(f"task replay failed: {result}")
        corrupt = work / "corrupt.elf"
        broken = bytearray(data)
        broken[cookie] ^= 1
        corrupt.write_bytes(broken)
        if model.simulate(corrupt) != (1, ["FAIL startup"]):
            raise ValueError("invalid startup data was not rejected")
        print(f"freertos-task: load={load} B static={static} B MSP=2048 B task stacks=2048 B "
              f"sha256={hashlib.sha256(data).hexdigest()}")
        print(PASS)


if __name__ == "__main__":
    main()
