"""Exercise public consumers outside the framework workspace, using frozen inputs."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
if not __package__:
    sys.path.insert(0, str(ROOT))
from devices.scripts.firmware_budget import check_ram_sections, mapped_region
from scripts.arm_image import check_elf

DP = ROOT / "devices/firmware/fr8029dp-bringup"
TARGET = "thumbv8m.main-none-eabi"


def fingerprint(*, exclude=()):
    # Include pending sources, not ignored captures or build caches.
    git = ["git", "-C", str(ROOT)]
    head = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    files = subprocess.check_output(git + ["ls-files", "-co", "--exclude-standard", "-z"])
    digest = hashlib.sha256()
    for filename in sorted(set(files.split(b"\0")) - {b""}):
        if os.fsdecode(filename) in exclude:
            continue
        path = ROOT / os.fsdecode(filename)
        if path.is_symlink() or not path.is_file():
            raise ValueError("expected regular sources in the framework")
        digest.update(filename + b"\0" + hashlib.sha256(path.read_bytes()).digest())
    return head, digest.hexdigest()


def check_revision(actual, expected):
    if actual != expected or subprocess.check_output(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--untracked-files=all"]):
        raise ValueError("expected a clean checkout at the specified full revision")


def check_features(graph, expected):
    names = [line.split("|")[0].split()[0] for line in graph.splitlines()]
    if names != ["external-services"] + (["moteframe-services"] if expected else []):
        raise ValueError("unexpected product dependencies")
    if expected and set(graph.splitlines()[1].split("|")[1].split(",")) != set(expected):
        raise ValueError("unexpected service features in external consumer")


def prepare(work, source, lock, relative, dependency, *, arm=False, entry="main.rs", runtime=None):
    (work / "src").mkdir(parents=True)
    shutil.copyfile(source / "src" / entry, work / "src" / entry)
    shutil.copyfile(lock, work / "Cargo.lock")
    text = (source / "Cargo.toml").read_text()
    needle = f'path = "{relative}"'
    if text.count(needle) != 1:
        raise ValueError("ambiguous product path")
    text = text.replace(needle, "path = " + json.dumps(str(dependency), ensure_ascii=False))
    if runtime is not None:
        needle = 'path = "../../devices/runtimes/mh1902t-rt"'
        if text.count(needle) != 2:
            raise ValueError("expected one target and one build reference to the template")
        text = text.replace(needle, "path = " + json.dumps(str(runtime), ensure_ascii=False))
        for name in ("build.rs", "src/standalone.rs"):
            shutil.copyfile(source / name, work / name)
    if arm:
        shutil.copyfile(source / "build.rs", work / "build.rs")
        profiles = (DP / "Cargo.toml").read_text().split("[profile.release]")
        if len(profiles) != 2:
            raise ValueError("expected the reviewed release profiles")
        text += "\n[workspace]\n\n[profile.release]" + profiles[1]
    (work / "Cargo.toml").write_text(text)


def cargo(work, env, *args):
    return subprocess.check_output(["cargo", *args, "--frozen"], cwd=work, env=env, text=True, timeout=600)


def host_product(work, env):
    sample = ROOT / "examples/external-services"
    prepare(work, sample, sample / "Cargo.lock", "../../devices/crates/moteframe-services",
            ROOT / "devices/crates/moteframe-services")
    subprocess.run(["cargo", "fmt", "--", "--check"], cwd=work, env=env, check=True, timeout=60)
    for flags in ([], ["--no-default-features"], ["--features", "full"]):
        full = "full" in flags
        subprocess.run(["cargo", "clippy", "--frozen", *flags, "--", "-D", "warnings"],
                       cwd=work, env=env, check=True, timeout=300)
        graph = cargo(work, env, "tree", "--prefix", "none", "-e", "normal", "--format", "{p}|{f}", *flags)
        check_features(graph, ("resources", "logging", "diagnostics") if full else ())
        for profile in ([], ["--release"]):
            output = cargo(work, env, "run", "--quiet", *profile, *flags).strip()
            if output != ("full: rollback and shared ownership verified" if full else "minimal: no services"):
                raise ValueError("unexpected host acceptance result")
            print("release" if profile else "debug", output)


MH_TARGET = "thumbv7m-none-eabi"
UARTS = ((), ("uart1",), ("uart2",), ("uart1", "uart2"))


def check_mh_features(graph, selection, work, chip, runtime=None):
    features = ",".join(selection)
    expected = [f"external-mh1902t v0.1.0 ({work})|{features}", f"mh1902t-chip v0.1.0 ({chip})|{features}"]
    if runtime is not None:
        template = f"`-- mh1902t-rt v0.1.0 ({runtime})|"
        flags = ",".join(("startup", *selection))
        expected = [f"external-mh1902t v0.1.0 ({work})|{flags}", "|-- " + expected[1],
                    template, "[build-dependencies]", template]
    if graph.splitlines() != expected:
        raise ValueError("unexpected MH1902T consumer dependency or feature selection")


def check_mh_artifact(messages, target_dir):
    files = [Path(filename) for item in map(json.loads, messages.splitlines())
             if item["reason"] == "compiler-artifact" and item["target"]["name"] == "external_mh1902t"
             and item["target"]["kind"] == ["lib"] for filename in item["filenames"] if filename.endswith(".rlib")]
    library = Path(target_dir) / MH_TARGET / "release/libexternal_mh1902t.rlib"
    if files != [library] or not library.is_file() or not library.stat().st_size:
        raise ValueError("missing external MH1902T target library")


STARTUP_IRQS = {"uart1": (6, "Uart1Irq"), "timer0": (9, "Timer0"),
                "exti2": (15, "Exti2Irq"), "uart2": (29, "Uart2Irq")}


def check_startup_vectors(words, symbols, selection, *, bare_traps=False):
    """Require the final binary's handlers, including inactive and reserved slots."""
    slots = ["__stack_top", "Reset", "Unexpected", "HardFault", "Unexpected", "Unexpected", "Unexpected",
             None, None, None, None, "Svc", "Unexpected", None, "PendSv", "SysTick"] + ["Unexpected"] * 33
    for port, (irq, handler) in STARTUP_IRQS.items():
        if port in selection:
            slots[16 + irq] = handler
        elif handler in symbols:
            raise ValueError("inactive IRQ handler in synthetic image")
    required = set(slots) - {None}
    handlers = required - {"__stack_top"}
    # The SDK reference's bare SVC and PendSV both call fail(2). LLVM
    # folds them with Unexpected. Never infer this exception from the ELF.
    if bare_traps:
        if not all(symbols.get(name) == symbols.get("Unexpected") for name in ("Svc", "PendSv")):
            raise ValueError("wrong bare trap ownership")
        handlers -= {"Svc", "PendSv"}
    if (not required <= symbols.keys()
            or len({symbols[h] for h in handlers}) != len(handlers)
            or any(not symbols[h] & 1 for h in handlers)
            or tuple(words) != tuple(symbols[name] if name else 0 for name in slots)):
        raise ValueError("unexpected startup vectors")


def check_startup_elf(path, selection):
    from elftools.elf.elffile import ELFFile
    with path.open("rb") as stream:
        image = ELFFile(stream)
        check_elf(image, "mh1902t", MH_TARGET)
        table = {s.name: s for s in image.get_section_by_name(".symtab").iter_symbols()}
        symbols = {name: s["st_value"] for name, s in table.items()}
        check_ram_sections(image.iter_sections())
        mapped_region(image, 0x01002000, 0x01006000, 0x20000000, 0x20008000, table, ())
        vectors = image.get_section_by_name(".vectors")
        data = image.get_section_by_name(".data")
        bss = image.get_section_by_name(".bss")
        # Reset reads initialized words from the physical load address.
        copies = [s["p_paddr"] + data["sh_addr"] - s["p_vaddr"] for s in image.iter_segments()
                  if s["p_type"] == "PT_LOAD"
                  and s["p_vaddr"] <= data["sh_addr"] < s["p_vaddr"] + s["p_filesz"]]
        if copies != [symbols.get("__data_load")]:
            raise ValueError("wrong startup data source")
        for name, section in (("data", data), ("bss", bss)):
            if (symbols.get(f"__{name}_start") != section["sh_addr"]
                    or symbols.get(f"__{name}_end") != section["sh_addr"] + section["sh_size"]):
                raise ValueError("wrong startup RAM bounds")
        if (image["e_type"] != "ET_EXEC" or vectors["sh_addr"] != 0x01002000 or vectors["sh_size"] != 196
                or symbols.get("ReferenceVectors") != vectors["sh_addr"]
                or symbols.get("Reset") != image.header["e_entry"]
                or symbols.get("__stack_top") != 0x20008000 or symbols.get("__stack_bottom") != 0x20007800
                or data["sh_addr"] != 0x20000000 or data.data() != struct.pack("<I", 0x1902)
                or not bss["sh_size"]
                or {"Timer0", "start_scheduler", "pvPortMalloc", "__rust_alloc"} & symbols.keys()):
            raise ValueError("unexpected standalone MH1902T image or memory policy")
        check_startup_vectors(struct.unpack("<49I", vectors.data()), symbols, selection)


def check_startup_corruption(path, selection):
    """Alter only ELF32 headers in disposable copies of a known-good final link."""
    from elftools.elf.elffile import ELFFile
    with path.open("rb") as stream:
        elf = ELFFile(stream)
        headers = {s["p_vaddr"]: elf["e_phoff"] + i * elf["e_phentsize"]
                   for i, s in enumerate(elf.iter_segments()) if s["p_type"] == "PT_LOAD"}
        vectors = headers[0x01002000]
        data = headers[0x20000000]
        bss = headers[elf.get_section_by_name(".bss")["sh_addr"]]
        section = elf["e_shoff"] + elf.get_section_index(".bss") * elf["e_shentsize"]
    # Elf32_Phdr offsets 8/12/16 are VMA/LMA/file size. Elf32_Shdr + 12 is sh_addr.
    cases = (
        ("section not backed by load bytes", [(vectors+16, 192)]),
        ("unexpected run address", [(vectors+8, 0x01002100)]),
        ("outside image or truncated load", [(data+12, 0x01006000)]),
        ("wrong startup data source", [(data+12, 0x01005ffc)]),
        ("overlapping physical regions", [(bss+8, 0x20007800), (section+12, 0x20007800)]),
    )
    original = path.read_bytes()
    with tempfile.TemporaryDirectory(prefix="mf-bad-startup-") as tmp:
        wrong = Path(tmp) / "corrupt.elf"
        for cause, patches in cases:
            blob = bytearray(original)
            for offset, value in patches:
                struct.pack_into("<I", blob, offset, value)
            wrong.write_bytes(blob)
            try:
                check_startup_elf(wrong, selection)
            except ValueError as error:
                if str(error) != cause:
                    raise
            else:
                raise ValueError("startup corruption accepted: " + cause)


def mh_product(work, env):
    """Test the chip alone and the opt-in final link without a kernel or reference firmware."""
    sample = ROOT / "examples/external-mh1902t"
    chip = ROOT / "devices/chips/megahunt/mh1902t"
    runtime = ROOT / "devices/runtimes/mh1902t-rt"
    prepare(work, sample, sample / "Cargo.lock", "../../devices/chips/megahunt/mh1902t", chip,
            entry="lib.rs", runtime=runtime)
    env = env.copy()
    env.pop("FREERTOS_KERNEL_DIR", None)
    subprocess.run(["cargo", "fmt", "--", "--check"], cwd=work, env=env, check=True, timeout=60)
    for selection in UARTS:
        flags = ["--no-default-features", "--features", ",".join(selection)]
        graph = cargo(work, env, "tree", "--target", MH_TARGET, "--edges", "normal,build",
                      "--prefix", "none", "--format", "{p}|{f}", *flags)
        check_mh_features(graph, selection, work, chip)
        subprocess.run(["cargo", "clippy", "--frozen", "--all-targets", *flags, "--", "-D", "warnings"],
                       cwd=work, env=env, check=True, timeout=300)
        for profile in ([], ["--release"]):
            result = cargo(work, env, "test", "--lib", *profile, *flags)
            if f"test result: ok. {1 + len(selection)} passed; 0 failed; 0 ignored;" not in result:
                raise ValueError("incomplete MH1902T host checks")
        messages = cargo(work, env, "build", "--target", MH_TARGET, "--release", "--lib",
                         "--message-format=json-render-diagnostics", *flags)
        check_mh_artifact(messages, env["CARGO_TARGET_DIR"])
        startup = ["--no-default-features", "--features", ",".join(("startup", *selection))]
        graph = cargo(work, env, "tree", "--target", MH_TARGET, "--edges", "normal,build",
                      "--charset", "ascii", "--format", "{p}|{f}", *startup)
        check_mh_features(graph, selection, work, chip, runtime)
        binary = "external-mh1902t-startup"
        flags = ["--target", MH_TARGET, "--release", "--bin", binary, *startup]
        subprocess.run(["cargo", "clippy", "--frozen", *flags, "--", "-D", "warnings"],
                       cwd=work, env=env, check=True, timeout=300)
        cargo(work, env, "build", *flags)
        image = Path(env["CARGO_TARGET_DIR"]) / MH_TARGET / "release" / binary
        check_startup_elf(image, selection)
        check_startup_corruption(image, selection)
        print("external-mh1902t", "+".join(selection) or "off", "host debug/release, ARM rlib and startup ELF verified")
    wrong = subprocess.run(["cargo", "check", "--frozen", "--target", TARGET, "--features", "startup"],
                           cwd=work, env=env, capture_output=True, text=True, timeout=120)
    cause = 'Error: "MH1902T startup requires thumbv7m-none-eabi"'
    if wrong.returncode != 101 or cause not in map(str.strip, wrong.stderr.splitlines()):
        raise ValueError("wrong startup target was not rejected by the consumer")


def check_lock_subset(original, derived):
    import tomllib

    def identities(path):
        return {(item["name"], item["version"], item.get("source"), item.get("checksum"))
                for item in tomllib.loads(path.read_text())["package"]}
    packages = identities(derived)
    if not packages or not packages <= identities(original):
        raise ValueError("external build resolved an unpinned package")


def arm_product(work, env):
    # Reuse the reviewed public link fixture, lock and synthetic parameters from device CI.
    from elftools.elf.elffile import ELFFile
    prepare(work, DP / "tests/product-link", DP / "Cargo.lock", "../..", DP, arm=True)
    # The external graph excludes unused optional members of the parent workspace.
    subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1"],
                   cwd=work, env=env, check=True, stdout=subprocess.DEVNULL, timeout=120)
    check_lock_subset(DP / "Cargo.lock", work / "Cargo.lock")
    public = work / "synthetic.sec1"
    public.write_bytes(bytes.fromhex(
        "041e18532fd4754c02f3041d9c75ceb33b83ffd81ac7ce4fe882ccb1c98bc5896e"
        "a46c311c4e2ff40dd96a3653e6e45445d32dfe486eced75c7a90c6a18881c0a3"))
    env.update(FR29DP_RELEASE_PUBLIC_KEY=str(public), FR29DP_OTA_DEVICE_ID="0123456789abcdef",
               FR29DP_BLE_EVENT_TIMING="01234567", FR29DP_BLE_STATIC_ADDRESS="D5A1B2C3D4E5",
               FR29DP_FT_SHA256="e3cb5f717537122e3727f804c7e7b3d9abe2cde9f38a6384ec580d72d83e2a20",
               FR29DP_AB_SLOT="A", FR29DP_RELEASE_SEQUENCE="17")
    for rtos in (False, True):
        features = "peripheral,freertos" if rtos else "peripheral"
        cargo(work, env, "build", "--target", TARGET, "--profile", "gatt", "--features", features)
        elf = Path(env["CARGO_TARGET_DIR"]) / TARGET / "gatt/fr8029dp-product-link"
        with elf.open("rb") as stream:
            image = ELFFile(stream)
            check_elf(image, "fr8029dp", TARGET)
            symbols = {s.name for s in image.get_section_by_name(".symtab").iter_symbols()}
        if "fr29dp_main" not in symbols or ("fr29dp_heartbeat_task" in symbols) != rtos:
            raise ValueError("unexpected FR8029DP runtime symbols")
        print(features, hashlib.sha256(elf.read_bytes()).hexdigest())


def check_conflict(work, env):
    """Fail if the real target accepts two exclusive qualification roles."""
    result = subprocess.run(
        ["cargo", "check", "--frozen", "--target", TARGET, "--profile", "gatt",
         "--bin", "fr8029dp-product-link", "--no-default-features", "--features", "peripheral,dual"],
        cwd=work, env=env, capture_output=True, text=True, timeout=300)
    if not result.returncode or "select exactly one FR8029DP GATT qualification profile" not in result.stderr:
        raise ValueError("expected FR8029DP role conflict was not observed")
    print("conflicting GATT roles rejected")


def main():
    before = fingerprint()
    expected = os.environ.get("MOTEFRAME_PRODUCT_REVISION")
    if expected is not None:
        check_revision(before[0], expected)
    print("pinned" if expected is not None else "candidate", "HEAD and source fingerprint", *before)
    try:
        with tempfile.TemporaryDirectory(prefix="mf-product-") as folder:
            base = Path(folder).resolve()
            env = dict(os.environ, CARGO_TARGET_DIR=str(base / "target"), CARGO_NET_OFFLINE="true",
                       RUSTUP_TOOLCHAIN=subprocess.check_output(
                           ["rustup", "show", "active-toolchain"], cwd=ROOT, text=True).split()[0])
            host_product(base / "host", env)
            mh_product(base / "mh", env)
            arm_product(base / "arm", env)
            check_conflict(base / "arm", env)
            if expected is not None:
                # The pinned CI lane provides QEMU, the model Python and kernel.
                for extra in ([], ["--qspi-read"], ["--qspi-model"], ["--ota"]):
                    subprocess.run([sys.executable, "-B", "-m", "scripts.layout_probe", *extra],
                                   cwd=ROOT, env=env, check=True, timeout=300)
                subprocess.run([sys.executable, "-B", "-m", "scripts.boot_probe"],
                               cwd=ROOT, env=env, check=True, timeout=600)
                subprocess.run([sys.executable, "-B", "-m", "scripts.sram_probe"],
                               cwd=ROOT, env=env, check=True, timeout=300)
    finally:
        after = fingerprint()
        if expected is not None:
            check_revision(after[0], expected)
        if after != before:
            raise ValueError("framework inputs changed during product builds")


if __name__ == "__main__":
    main()
    from assurance import receipt
    receipt("product")
