"""Run independent UART IRQ consumers on a Cortex-M3 model, entirely offline."""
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
SOURCE = ROOT / "scripts/probes/uart-irq"
POLICY = ROOT / "scripts/probes/freertos-task"
RUNTIMES = ROOT / "devices/runtimes"
CHIP = ROOT / "devices/chips/megahunt/mh1902t"
TARGET = check_product.MH_TARGET
RAM = 0x20000000
SIZE = 65536


def prepare(work):
    def dep(path, optional=False):
        source = json.dumps(str(path), ensure_ascii=False)
        flag = ", optional=true" if optional else ""
        return f'{{path={source}, version="=0.1.0", default-features=false{flag}}}'

    (work / "Cargo.toml").write_text(f"""[workspace]
[package]
name = "uart-irq"
version = "0.0.0"
edition = "2024"

[features]
uart1 = ["mh1902t-uart-irq/uart1"]
uart2 = ["mh1902t-uart-irq/uart2"]
freertos = ["dep:moteframe-firmware-build", "dep:moteframe-runtime-freertos"]

[dependencies]
mh1902t-chip = {dep(CHIP)}
mh1902t-rt = {dep(RUNTIMES / "mh1902t-rt")}
mh1902t-uart-irq = {dep(RUNTIMES / "mh1902t-uart-irq")}
moteframe-runtime-freertos = {dep(RUNTIMES / "freertos-runtime", optional=True)}

[build-dependencies]
mh1902t-rt = {dep(RUNTIMES / "mh1902t-rt")}
moteframe-firmware-build = {dep(RUNTIMES / "freertos", optional=True)}

[profile.release]
opt-level = "s"
codegen-units = 1
lto = true
panic = "abort"

[lints.clippy]
undocumented_unsafe_blocks = "deny"
""")
    (work / "src").mkdir()
    for name in ("build.rs", "src/main.rs", "Cargo.lock"):
        shutil.copyfile(SOURCE / Path(name).name, work / name)


def prepare_policy(work):
    headers = work / "policy/freestanding"
    headers.mkdir(parents=True)
    for name in ("policy.c", "FreeRTOSConfig.h"):
        shutil.copyfile(POLICY / name, work / "policy" / name)
    (headers / "stdlib.h").write_text("#include <stddef.h>\n")
    (headers / "string.h").write_text("#include <stddef.h>\nvoid *memset(void *, int, size_t);\n")


def build(work, ports, freertos):
    env = dict(os.environ, CARGO_TARGET_DIR=str(work / "target"), RUSTUP_AUTO_INSTALL="0",
               CARGO_NET_OFFLINE="true",
               RUSTUP_TOOLCHAIN=doctor.output("rustup", "show", "active-toolchain").split()[0])
    if freertos:
        env["FREERTOS_KERNEL_DIR"] = str(doctor.kernel_path())
    else:
        env.pop("FREERTOS_KERNEL_DIR", None)

    def cargo(action, *args):
        result = subprocess.run(["cargo", action, *args], cwd=work, env=env,
                                text=True, capture_output=True, timeout=180)
        if result.returncode:
            raise ValueError(f"uart-irq consumer cargo {action} failed (status {result.returncode})")
        return result.stdout

    features = ",".join(("freertos", *ports) if freertos else ports)
    if not freertos and ports == ("uart1",):
        cargo("fmt", "--", "--check")
    args = ["--frozen", "--target", TARGET, "--no-default-features", "--features", features]
    root = f"uart-irq v0.0.0 ({work})|{features}"
    rt = f"mh1902t-rt v0.1.0 ({RUNTIMES}/mh1902t-rt)|"
    chip = f"mh1902t-chip v0.1.0 ({CHIP})|{','.join(ports)}"
    irq = f"mh1902t-uart-irq v0.1.0 ({RUNTIMES}/mh1902t-uart-irq)|{','.join(ports)}"
    normal, host = [root, chip, rt, irq, chip], [root, rt]
    if freertos:
        normal.append(f"moteframe-runtime-freertos v0.1.0 ({RUNTIMES}/freertos-runtime)|")
        host.append(f"moteframe-firmware-build v0.1.0 ({RUNTIMES}/freertos)|")
    for edges, rows in (("normal", normal), ("build", host)):
        tree = cargo("tree", *args, "--edges", edges, "--prefix", "none", "--format", "{p}|{f}")
        if tree.splitlines() != rows:
            raise ValueError(f"unexpected uart-irq {edges} graph for {features}")
    args += ["--release", "--bin", "uart-irq"]
    cargo("clippy", *args, "--", "-D", "warnings")
    cargo("build", *args)
    return work / "target" / TARGET / "release/uart-irq"


def check_image(model, data, ports, freertos):
    """Match executable sections to their PT_LOAD records, vectors and RAM owners."""
    header = arm_image.arm_header(data)
    entry, sections, symbols = model.tables(data)
    if not 0 < header[13] < len(sections) or sections[header[13]][1] != 3:
        raise ValueError("invalid UART model section names")
    start, length = sections[header[13]][4:6]
    if start + length > len(data):
        raise ValueError("truncated UART model section names")
    names = data[start:start + length]
    named = [s for s in sections if names.startswith(b".ARM.attributes\0", s[0])]
    if (len(named) != 1 or named[0][1:3] != (0x70000003, 0)
            or sum(s[1] == 0x70000003 for s in sections) != 1):
        raise ValueError("missing or ambiguous ARM attributes section")
    attrs, = named
    if attrs[4] + attrs[5] > len(data):
        raise ValueError("truncated ARM attributes")
    arm_image.arm_attributes(data[attrs[4]:attrs[4] + attrs[5]], "mh1902t", header[7], TARGET)
    values = {name: value for name, (value, _, _) in symbols.items()}
    allocated = [s for s in sections if s[2] & 2 and s[5]]
    vectors, text, initialized, zero = allocated
    base, end = values["__bss_start"], values["__bss_end"]
    if ([s[1] for s in allocated] != [1, 1, 1, 8] or vectors[3] != 0 or vectors[5] != 196
            or values["ReferenceVectors"] != 0 or values["Reset"] != entry or text[3] != 196
            or values["__stack_top"] != RAM + SIZE or values["__stack_bottom"] != RAM + SIZE - 2048
            or initialized[3] != RAM or values["__data_start"] != RAM
            or values["__data_end"] != RAM + initialized[5] or zero[3] != base or base + zero[5] != end
            or not values["__data_end"] <= base < end <= values["__stack_bottom"]):
        raise ValueError("wrong UART model entry, sections or MSP")
    check_product.check_startup_vectors(struct.unpack_from("<49I", data, vectors[4]), values, ports)
    loads = []
    for i in range(header[10]):
        kind, offset, dst, addr, size, memory, flags, _ = struct.unpack_from("<8I", data, header[5] + i * header[9])
        if kind == 1:
            loads.append((offset, dst, addr, size, memory, flags))
    expected = [(s[4], s[3], addr, 0 if s is zero else s[5], s[5], flags)
                for s, addr, flags in zip(allocated, (0, 196, values["__data_load"], base), (4, 5, 6, 6))]
    if loads != expected or any(offset + size > len(data) or (size and addr + size > SIZE)
                                for offset, _, addr, size, _, _ in loads):
        raise ValueError("wrong UART model load")
    disjoint([(addr, size) for _, _, addr, size, _, _ in loads])

    kernel = {"xTaskCreateStatic", "vTaskStartScheduler", "xPortStartScheduler", "xTaskGetTickCount",
              "vTaskDelay", "worker", "vApplicationIdleHook"}
    forbidden = {"malloc", "calloc", "realloc", "free", "pvPortMalloc", "vPortFree", "xTaskCreate",
                 "vTaskDelete", "vPortSVCHandler_C", "Timer0"}
    if (kernel & symbols.keys() != (kernel if freertos else set()) or forbidden & symbols.keys()
            or any("__rust_alloc" in name for name in symbols)):
        raise ValueError("unexpected UART model runtime or allocation")
    tasks = {"worker_stack": 1024, "idle_stack": 1024, "worker_tcb": 76, "idle_tcb": 76} if freertos else {}
    queues = {p.upper() + "_PORT" for p in ports}
    if ({n for n in symbols if n.endswith(("_stack", "_tcb"))} != tasks.keys()
            or {"UART1_PORT", "UART2_PORT"} & symbols.keys() != queues):
        raise ValueError("wrong UART queue or task inventory")
    spans = []
    for name in tasks.keys() | queues:
        start, length, section = symbols[name]
        owner = sections[section]
        if (start % (8 if name.endswith("_stack") else 4)
                or not owner[3] <= start < start + length <= owner[3] + owner[5]
                or (name in tasks and (length != tasks[name] or owner is not zero))
                or (name in queues and (length < 16 or owner not in (initialized, zero)))):
            raise ValueError(f"unexpected static storage for {name}")
        spans.append((start, length))
    disjoint(spans)
    return sum(s[3] for s in loads), end - RAM, sum(size for n, size in tasks.items() if n.endswith("_stack"))


def corrupted_attributes(model, data, freertos):
    """Reject missing names, wrong flags and ambiguous ARM metadata in a real ELF."""
    header = arm_image.arm_header(data)
    _, sections, _ = model.tables(data)
    idx, = [i for i, s in enumerate(sections) if s[1] == 0x70000003]
    other = header[13]  # give the string table a second .ARM.attributes name
    for row, field, value in ((idx, 0, 0), (idx, 2, 1), (other, 0, sections[idx][0])):
        wrong = bytearray(data)
        struct.pack_into("<I", wrong, header[6] + row * header[11] + 4 * field, value)
        try:
            check_image(model, wrong, ("uart1", "uart2"), freertos)
        except ValueError as error:
            if str(error) != "missing or ambiguous ARM attributes section":
                raise
        else:
            raise ValueError("invalid UART ARM attributes accepted")


def crossed_vectors(model, data, freertos, work):
    """A miswired consumer must fail both the ELF check and the real ISR entry check."""
    _, sections, _ = model.tables(data)
    vectors, = [s for s in sections if s[2] & 2 and s[3] == 0 and s[5] == 196]
    wrong = bytearray(data)
    first = vectors[4] + (16 + 6) * 4
    second = vectors[4] + (16 + 29) * 4
    wrong[first:first + 4], wrong[second:second + 4] = wrong[second:second + 4], wrong[first:first + 4]
    try:
        check_image(model, wrong, ("uart1", "uart2"), freertos)
    except ValueError as error:
        if str(error) != "unexpected startup vectors":
            raise
    else:
        raise ValueError("crossed UART vectors accepted")
    broken = work / "crossed.elf"
    broken.write_bytes(wrong)
    if model.simulate(broken) != (1, ["FAIL UART contract"]):
        raise ValueError("model did not reject crossed IRQs")


def main():
    # Reuse host-only ELF parsing and QEMU launch code. The external Cargo
    # workspace never imports or compiles any reference firmware source.
    spec = importlib.util.spec_from_file_location("model", ROOT / "devices/firmware/mh1902t-bringup/check.py")
    model = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(model)
    with tempfile.TemporaryDirectory(prefix="mf-uart-irq-") as tmp:
        work = Path(tmp).resolve()
        prepare(work)
        for runtime in ("bare", "freertos"):
            freertos = runtime == "freertos"
            if freertos:
                prepare_policy(work)
            for ports in check_product.UARTS[1:]:
                profile = "dual" if len(ports) == 2 else ports[0]
                label = f"uart-irq {runtime} {profile}"
                image = build(work, ports, freertos)
                data = image.read_bytes()
                load, static, stacks = check_image(model, data, ports, freertos)
                result = model.simulate(image)
                if result != (0, ["PASS uart-irq rx tx masks fault isolated"]):
                    raise ValueError(f"{label} replay failed: {result}")
                if len(ports) == 2:
                    corrupted_attributes(model, data, freertos)
                    crossed_vectors(model, data, freertos, work)
                print(f"{label}: load={load} B static={static} B MSP=2048 B task stacks={stacks} B "
                      f"sha256={hashlib.sha256(data).hexdigest()}")
                print(f"PASS {label} rx tx masks fault isolated")


if __name__ == "__main__":
    main()
