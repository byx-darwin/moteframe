"""Build a synthetic 128 KiB XIP consumer and a separately linked MPS2 replay."""
import argparse
from dataclasses import dataclass, replace
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from scripts import check_product, doctor, ota_probe, uart_probe
from scripts.mh1902t_layout import Layout, inspect

PORTS = ("uart1", "uart2")
PASS = "PASS layout vtor irq15 uart1 uart2 adc i2c"
MODEL_BASE = 0x00100000
TARGET_BASE = 0x01008000
LIMIT = 128 * 1024
SCRATCH = 0x01040000


@dataclass(frozen=True)
class Probe:
    """The target origin remains fixed even when replay uses a different VTOR."""
    origin: int
    qspi_read: bool
    qspi_model: bool
    ota: bool

    @property
    def success(self):
        return PASS + (" ota" if self.ota else "")


def policy(runtime, base, *, qspi_model=False, ota=False):
    """Explicit example assumptions, never defaults for a physical part."""
    if ota:
        ota_probe.validate(base, LIMIT)
    if (qspi_model or ota) and base < SCRATCH + 4096 and base + LIMIT > SCRATCH:
        raise ValueError("application window overlaps synthetic scratch")
    reserved = [[0x01000000, 0x01001000]]
    if base > 0x01001000:
        reserved.append([0x01001000, base])
    if base + LIMIT < 0x01080000:
        reserved.append([base + LIMIT, 0x01080000])
    ranges = ", ".join(f"[{a:#x}, {b:#x}]" for a, b in reserved)
    text = f"""flash = [0x01000000, 0x01080000]
reserved = [{ranges}]
image_start = {base:#x}
image_bytes = {LIMIT}
ram = [0x20000000, 0x20010000]
msp_bytes = {ota_probe.STACK if ota and runtime == "bare" else 2048}
min_free_ram = 4096
runtime = "{runtime}"
irqs = ["uart1", "uart2", "exti2"]
"""
    if runtime == "freertos":
        text += f"[tasks]\nworker = [{ota_probe.STACK if ota else 1024}, 76]\nidle = [1024, 76]\n"
    return text.encode()


def substitute(text, old, new):
    if text.count(old) != 1:
        raise ValueError("independent UART consumer template changed")
    return text.replace(old, new)


def prepare(work, base, probe):
    """Specialize only the generated workspace. Preserve the frozen UART migration inputs."""
    work.mkdir()
    uart_probe.prepare(work)
    manifest = work / "Cargo.toml"
    pair = "default-features=false}\nmh1902t-rt ="
    features = ["external-adc", "i2c-step"]
    if probe.qspi_read:
        features.append("qspi-model" if probe.qspi_model else "qspi-read")
    manifest.write_text(substitute(manifest.read_text(), pair,
                                   "default-features=false, features=" + json.dumps(features) + "}\nmh1902t-rt ="))
    shutil.copyfile(uart_probe.SOURCE / "layout.lock", work / "Cargo.lock")
    build = work / "build.rs"
    build.write_text(substitute(build.read_text(), "0x00000000, LENGTH = 64K",
                                f"0x{base:08x}, LENGTH = 128K"))
    main = work / "src/main.rs"
    code = main.read_text()
    first = code.index("// SAFETY: the model owns")
    last = code.index("\n\nfn exit(", first)
    code = code[:first] + "mod layout;" + code[last:]
    queue = "queue(&UART2_PORT, &SECOND, 0x34);"
    code = substitute(code, queue, queue + "\n    layout::pend();")
    code = substitute(code, r'exit(c"PASS uart-irq rx tx masks fault isolated\n", true)', "layout::finish()")
    main.write_text(code)
    shutil.copyfile(uart_probe.SOURCE / "layout.rs", main.with_name("layout.rs"))
    (main.parent / "layout").mkdir()
    shutil.copyfile(uart_probe.SOURCE / "peripherals.rs", main.parent / "layout/peripherals.rs")
    if probe.qspi_read:
        layout = main.with_name("layout.rs")
        modules = "mod peripherals;\nmod qspi;"
        qspi = (uart_probe.SOURCE / "qspi.rs").read_text()
        if probe.qspi_model:
            modules = "mod nor;\n" + modules + f"\n\nconst SCRATCH: u32 = {SCRATCH:#x};"
            shutil.copyfile(uart_probe.SOURCE / "nor.rs", main.parent / "layout/nor.rs")
            # Keep the running image out of the synthetic grant. Expose only
            # one extra scratch sector above both example image windows.
            qspi = substitute(qspi, "&[BASE + 4096..BASE + 65_536, BASE + 196_608..BASE + 524_288]",
                              "super::nor::EXCLUDED")
            marker = "                    let start = BASE + 65_536;"
            qspi = substitute(qspi, marker, "                    super::nor::exercise(found);\n" + marker)
        (main.parent / "layout/qspi.rs").write_text(qspi)
        code = substitute(layout.read_text(), "mod peripherals;", modules)
        layout.write_text(substitute(code, "    super::boot()", "    qspi::exercise();\n    super::boot()"))
    if probe.ota:
        ota_probe.prepare(work, probe.origin, substitute)


def environment(work, freertos):
    toolchain = doctor.output("rustup", "show", "active-toolchain")
    if not toolchain:
        raise ValueError("prepare the project's pinned Rust toolchain")
    env = dict(os.environ, CARGO_TARGET_DIR=str(work / "target"), RUSTUP_AUTO_INSTALL="0",
               CARGO_NET_OFFLINE="true", RUSTUP_TOOLCHAIN=toolchain.split()[0])
    if freertos:
        env["FREERTOS_KERNEL_DIR"] = str(doctor.kernel_path())
    else:
        env.pop("FREERTOS_KERNEL_DIR", None)
    return env


def build(work, freertos, probe):
    """Resolve only public packages with a separate frozen consumer lock."""
    env = environment(work, freertos)
    features = "freertos,uart1,uart2" if freertos else "uart1,uart2"
    args = ["--frozen", "--target", uart_probe.TARGET, "--no-default-features", "--features", features]

    def cargo(*command):
        return subprocess.run(["cargo", *command], cwd=work, env=env, text=True, capture_output=True,
                              check=True, timeout=180).stdout

    cargo("fmt", "--", "--check")
    rt = uart_probe.RUNTIMES
    root = f"uart-irq v0.0.0 ({work})|{features}"
    startup = f"mh1902t-rt v0.1.0 ({rt}/mh1902t-rt)|"
    extra = ",qspi-read" if probe.qspi_read else ""
    if probe.qspi_model:
        extra = ",qspi-model" + extra
    chip = f"mh1902t-chip v0.1.0 ({uart_probe.CHIP})|adc,external-adc,i2c,i2c-step{extra},uart1,uart2"
    i2c = f"moteframe-i2c v0.2.0 ({uart_probe.ROOT}/crates/moteframe-i2c)|controller"
    irq = f"mh1902t-uart-irq v0.1.0 ({rt}/mh1902t-uart-irq)|uart1,uart2"
    normal, host = [root, chip, i2c, startup, irq, chip, i2c], [root, startup]
    if probe.ota:
        normal.extend(ota_probe.graph())
    if freertos:
        normal.append(f"moteframe-runtime-freertos v0.1.0 ({rt}/freertos-runtime)|")
        host.append(f"moteframe-firmware-build v0.1.0 ({rt}/freertos)|")
    for edge, rows in (("normal", normal), ("build", host)):
        tree = cargo("tree", *args, "--edges", edge, "--no-dedupe", "--prefix", "none", "--format", "{p}|{f}")
        if tree.splitlines() != rows:
            raise ValueError(f"unexpected layout {edge} graph for {features}")
    args += ["--release", "--bin", "uart-irq"]
    cargo("clippy", *args, "--", "-D", "warnings")
    cargo("build", *args)
    return work / "target" / uart_probe.TARGET / "release/uart-irq"


def patch_word(blob, offset, value):
    altered = bytearray(blob)
    struct.pack_into("<I", altered, offset, value)
    return bytes(altered)


def reject(blob, layout, simulation, reason):
    try:
        inspect(blob, layout, simulation=simulation)
    except ValueError as error:
        if str(error) != reason:
            raise
    else:
        raise ValueError(f"accepted corrupt consumer: {reason}")


def inject(blob, layout, simulation):
    """Mutate the measured executable, not a report supplied by the verifier."""
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(blob))
    vec = elf.get_section_by_name(".vectors")["sh_offset"]
    words = struct.unpack_from("<49I", blob, vec)
    headers = {s["p_vaddr"]: elf["e_phoff"] + i * elf["e_phentsize"]
               for i, s in enumerate(elf.iter_segments()) if s["p_type"] == "PT_LOAD"}
    ram = headers[layout.ram[0]]
    text = elf["e_shoff"] + elf.get_section_index(".text") * elf["e_shentsize"]
    data = elf["e_shoff"] + elf.get_section_index(".data") * elf["e_shentsize"]
    text_flags = elf.get_section_by_name(".text")["sh_flags"]
    physical = struct.unpack_from("<I", blob, ram + 12)[0]
    end = layout.image_start + layout.image_bytes
    bad_irq = patch_word(blob, vec + 31*4, words[2])
    swapped = patch_word(patch_word(blob, vec + 22*4, words[45]), vec + 45*4, words[22])
    faults = [
        (24, words[1] ^ 1, "wrong application entry or vector table"),
        (vec, words[0] - 8, "unexpected startup vectors"),
        (vec + 4, words[1] ^ 1, "unexpected startup vectors"),
        (vec + 7*4, words[2], "unexpected startup vectors"),
        (vec + 11*4, words[2], "unexpected startup vectors"),
        (ram + 12, end - 4, "outside image or truncated load"),
        (ram + 12, physical + 4, "wrong startup data source"),
        (ram + 12, layout.image_start, "overlapping physical regions"),
        (ram + 8, layout.ram[1], "unexpected run address"),
        (ram + 24, 7, "unexpected RAM mapping"),
        (ram + 28, 3, "invalid load alignment"),
        (text + 4, 3, "invalid executable section"),
        (text + 8, text_flags | 0x400, "invalid executable section"),
    ]
    for offset, value, message in faults:
        reject(patch_word(blob, offset, value), layout, simulation, message)
    # An eight-byte aligned RAM segment can require stricter alignment than
    # the vector file offset. Alias an aligned word *inside* the vector table
    # so that this mutation specifically exercises file overlap rejection.
    alignment = max(1, struct.unpack_from("<I", blob, ram + 28)[0])
    alias_vector = vec + (layout.ram[0] - vec) % alignment
    if alias_vector >= vec + 49 * 4:
        raise ValueError("no aligned vector alias for RAM")
    for offset in (0, alias_vector):
        alias = patch_word(patch_word(blob, ram + 4, offset), data + 16, offset)
        reject(alias, layout, simulation, "overlapping ELF file regions")
    for wrong in bad_irq, swapped:
        reject(wrong, layout, simulation, "unexpected startup vectors")
    reject(blob, replace(layout, image_bytes=32768), simulation, "outside image or truncated load")
    reject(blob, replace(layout, irqs=PORTS), simulation, "inactive IRQ handler in synthetic image")
    reject(blob, replace(layout, min_free_ram=layout.ram[1] - layout.ram[0] - layout.msp_bytes),
           simulation, "insufficient RAM after static storage and MSP")
    reject(blob, replace(layout, msp_bytes=4096), simulation, "wrong RAM base or MSP reservation")
    if layout.runtime == "freertos":
        symbols = elf.get_section_by_name(".symtab")
        index, = (i for i, symbol in enumerate(symbols.iter_symbols()) if symbol.name == "worker_stack")
        address = symbols["sh_offset"] + index * symbols["sh_entsize"] + 4
        bss = elf.get_section_by_name(".bss")["sh_addr"]
        reject(patch_word(blob, address, bss), layout, simulation, "task overlaps another static object")
        reject(blob, replace(layout, tasks={"idle": [1024, 76]}), simulation,
               "incorrect startup, runtime or task inventory")
        reject(blob, replace(layout, tasks=dict(layout.tasks, worker=[512, 76])), simulation,
               "wrong static task storage")
    return bad_irq, swapped


def replay(model, work, blob, wrong_irq, crossed, probe):
    """The two words at zero emulate handoff only. IRQ dispatch must use the relocated VTOR."""
    from elftools.elf.elffile import ELFFile
    elf = ELFFile(io.BytesIO(blob))
    vectors = elf.get_section_by_name(".vectors").data()
    text = elf.get_section_by_name(".text")
    tail = elf.get_section_by_name(".symtab").get_symbol_by_name("LAYOUT_PAYLOAD")[0]["st_value"] + 32768
    offset = text["sh_offset"] + tail - text["sh_addr"]
    base = elf.get_section_by_name(".vectors")["sh_addr"]
    if not base + 32768 <= tail < base + LIMIT or blob[offset] != 0xa5:
        raise ValueError("missing payload beyond reference window")
    corrupted = blob[:offset] + b"\x00" + blob[offset+1:]
    boot = work / "boot.bin"
    image = work / "replay.elf"
    cases = [
        (blob, vectors[:8], (0, [probe.success])),
        (blob, vectors[:4] + vectors[8:12], (1, ["FAIL exception"])),
        (wrong_irq, vectors[:8], (1, ["FAIL exception"])),
        (crossed, vectors[:8], (1, ["FAIL UART contract"])),
        (corrupted, vectors[:8], (1, ["FAIL UART contract"])),
    ]
    if probe.qspi_read:
        # The first byte feeds the model's status. A skipped probe would still pass.
        first = offset - 32768
        if blob[first] != 0xa5:
            raise ValueError("missing QSPI status input")
        bad_status = blob[:first] + b"\xa1" + blob[first+1:]
        cases.append((bad_status, vectors[:8], (1, ["FAIL QSPI status"])))
        if probe.qspi_model:
            # Alter only the second byte. Preserve the identity and protection checks.
            if blob[first+1] != 0xa5:
                raise ValueError("missing QSPI readback input")
            bad_readback = blob[:first+1] + b"\x00" + blob[first+2:]
            cases.append((bad_readback, vectors[:8], (1, ["FAIL QSPI readback"])))
    if probe.ota:
        for pos, error in enumerate(ota_probe.FAULTS, offset - 32768 + 2):
            if blob[pos] != 0xa5:
                raise ValueError("missing OTA fault selector")
            cases.append((blob[:pos] + b"\x00" + blob[pos+1:], vectors[:8], (1, [error])))
    for data, entry, expected in cases:
        boot.write_bytes(entry)
        image.write_bytes(data)
        status = model.simulate(image, "-device", f"loader,file={boot},addr=0,force-raw=on")
        if status != expected:
            raise ValueError(f"unexpected layout replay result: {status}, expected {expected}")


def run(out=None, image_start=TARGET_BASE, qspi_read=False, qspi_model=False, ota=False, *, model_base=MODEL_BASE):
    probe = Probe(image_start, qspi_read or qspi_model or ota, qspi_model or ota, ota)
    specs = {rt: policy(rt, image_start, qspi_model=probe.qspi_model, ota=probe.ota) for rt in ("bare", "freertos")}
    policies = {rt: Layout.parse(raw) for rt, raw in specs.items()}
    before = check_product.fingerprint()
    if not doctor.kernel(doctor.kernel_path()):
        raise ValueError("prepare clean FreeRTOS-Kernel V11.2.0")
    spec = importlib.util.spec_from_file_location(
        "model", uart_probe.ROOT / "devices/firmware/mh1902t-bringup/check.py")
    model = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(model)
    rows = {}
    files = {}
    with tempfile.TemporaryDirectory(prefix="mf-layout-") as directory:
        for simulation, base in ((False, image_start), (True, model_base)):
            mapping = "mps2" if simulation else "target"
            work = Path(directory).resolve() / mapping
            prepare(work, base, probe)
            lock = (work / "Cargo.lock").read_bytes()
            for runtime in ("bare", "freertos"):
                if runtime == "freertos":
                    uart_probe.prepare_policy(work)
                    if probe.ota:
                        ota_probe.worker(work, substitute)
                layout = policies[runtime]
                if simulation:
                    layout = replace(layout, image_start=base, flash=(base, base + LIMIT), reserved=())
                elf = build(work, runtime == "freertos", probe)
                blob = elf.read_bytes()
                row = inspect(blob, layout, simulation=simulation)
                if not 32768 < row["load_bytes"] <= LIMIT or row["vtor"] != base:
                    raise ValueError("wrong large image or base")
                wrong = inject(blob, layout, simulation)
                if simulation:
                    replay(model, work, blob, *wrong, probe)
                    row["qemu"] = probe.success
                    if probe.ota:
                        row["ota_faults"] = ota_probe.FAULTS
                        row["ota_synthetic"] = dict(bytes=4611, resume=4096, origin=image_start, issued=33)
                    if probe.qspi_read:
                        row["qspi_fault"] = "FAIL QSPI status"
                    if probe.qspi_model:
                        row["qspi_model_fault"] = "FAIL QSPI readback"
                else:
                    files[f"{runtime}.toml"] = specs[runtime]
                    if probe.ota:
                        row["ota_lma"] = ota_probe.host(work, environment(work, False), blob, base, row)
                if probe.qspi_read:
                    row["qspi_read"] = True
                if probe.qspi_model:
                    row["qspi_model"] = True
                    row["scratch"] = [SCRATCH, SCRATCH + 4096]
                name = f"{mapping}-{runtime}"
                rows[name] = row
                files[name + ".elf"] = blob
                if (work / "Cargo.lock").read_bytes() != lock:
                    raise ValueError("consumer dependency lock changed")
                print(name, json.dumps(row, sort_keys=True), flush=True)
    if before != check_product.fingerprint() or not doctor.kernel(doctor.kernel_path()):
        raise ValueError("layout probe inputs changed")
    if out is not None:
        out = out.resolve()
        if out.is_relative_to(uart_probe.ROOT):
            raise ValueError("save synthetic evidence outside the framework checkout")
        out.mkdir(mode=0o700)
        for name, data in files.items():
            (out / name).write_bytes(data)
        (out / "report.json").write_text(json.dumps(dict(source=before, kernel=doctor.KERNEL,
                                                         images=rows), indent=2) + "\n")
    print("PASS MH1902T layout: two target links, two MPS2 replays, static and runtime faults")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="new external evidence directory")
    parser.add_argument("--qspi-read", action="store_true", help="exercise the read-only QSPI model at startup")
    parser.add_argument("--qspi-model", action="store_true",
                        help="exercise QSPI identification and simulated RAM-only erase, program and readback")
    parser.add_argument("--ota", action="store_true",
                        help="exercise durable reception on the RAM-only QSPI model and target ELF load bytes")
    parser.add_argument("--image-start", type=lambda s: int(s, 0), default=TARGET_BASE,
                        help="target link address in the synthetic Flash window (decimal or 0x...)")
    args = parser.parse_args()
    run(args.out, args.image_start, args.qspi_read, args.qspi_model, args.ota)
