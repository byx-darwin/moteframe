"""Offline fixed-address installation and loader-to-application replay."""
import argparse
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from scripts import check_product, doctor, layout_probe, ota_probe, uart_probe
from scripts.mh1902t_layout import Layout, inspect

SOURCE = uart_probe.ROOT / "scripts/probes/boot"
TARGET = 0x01000000
MODEL = 0x00100000
ORIGIN = 0x10000
LIMIT = 60 * 1024
STACK = 32768


def prepare(work):
    """Standalone workspace. No reference sources, shared target tree or product config."""
    work.mkdir()
    rt = uart_probe.RUNTIMES / "mh1902t-rt"

    def dep(path, features=()):
        return ('{path=' + json.dumps(str(path)) + ',version="=0.1.0",default-features=false,features='
                + json.dumps(features) + '}')

    (work / "Cargo.toml").write_text(f"""[workspace]
[package]
name="boot-consumer"
version="0.0.0"
edition="2024"
[features]
mps2=[]
[dependencies]
mh1902t-rt = {dep(rt)}
moteframe-ota = {dep(ota_probe.PACKAGE, ["boot"])}
p256 = {{version="=0.14.0",default-features=false,features=["ecdsa"]}}
[target.'cfg(not(target_os="none"))'.dependencies]
mh1902t-chip = {dep(uart_probe.CHIP, ["qspi-model"])}
[build-dependencies]
mh1902t-rt = {dep(rt)}
[[bin]]
name="loader"
path="loader.rs"
[[bin]]
name="exercise"
path="exercise.rs"
[profile.release]
opt-level="z"
codegen-units=1
lto=true
panic="abort"
[lints.clippy]
undocumented_unsafe_blocks="deny"
""")
    for name in ("build.rs", "fixture.rs", "loader.rs", "exercise.rs", "nor.rs"):
        shutil.copyfile(SOURCE / name, work / name)
    shutil.copyfile(SOURCE / "boot.lock", work / "Cargo.lock")


def cargo(work, *argv, data=None):
    result = subprocess.run(["cargo", *argv], cwd=work, env=layout_probe.environment(work, False),
                            capture_output=True, input=data, timeout=240, check=False)
    if result.returncode:
        raise ValueError("consumer failed: " + result.stderr.decode(errors="replace")[-3000:])
    return result.stdout


def build(work, simulation):
    args = ["--frozen", "--target", uart_probe.TARGET, "--no-default-features"]
    if simulation:
        args += ["--features", "mps2"]
    graph = cargo(work, "tree", *args, "--edges", "normal", "--format", "{p}|{f}").decode()
    if ("moteframe-ota v0.1.0" not in graph or "|boot,durable,maintenance-status,release-auth,sha256" not in graph
            or "mh1902t-rt v0.1.0" not in graph or "p256 v0.14.0" not in graph
            or any(x in graph for x in ("freertos", "mh1902t-chip", "bringup", "|std", ",std"))):
        raise ValueError("unexpected loader dependencies")
    args.extend(["--bin", "loader", "--release"])
    cargo(work, "clippy", *args, "--", "-D", "warnings")
    cargo(work, "build", *args)
    blob = (work / "target" / uart_probe.TARGET / "release/loader").read_bytes()
    base = MODEL if simulation else TARGET
    policy = Layout(flash=(base, base + 0x80000), image_start=base + 4096, image_bytes=LIMIT,
                    ram=(0x20000000, 0x20010000), msp_bytes=STACK, runtime="bare", irqs=(),
                    reserved=((base, base + 4096), (base + ORIGIN, base + 0x80000)), min_free_ram=4096)
    row = inspect(blob, policy, simulation=simulation)
    return blob, row


def exercise(work, data, app, base, runtime):
    """Use the entire checked PT_LOAD range, including gaps and .data LMA."""
    raw = ota_probe.payload(data, base + ORIGIN, app)
    rt = 1 if runtime == "bare" else 2
    args = ["--frozen", "--bin", "exercise"]
    packet = struct.pack("<IB", base, rt) + raw
    outputs = [cargo(work, "run", *args, *profile, data=packet) for profile in ([], ["--release"])]
    size = 0x76000 - ORIGIN
    if outputs[0] != outputs[1] or len(outputs[0]) != 32 + 147 + 4 * size:
        raise ValueError("inconsistent frozen boot replay between debug and release")
    blob = outputs[0]
    initial, installed, restored, promoted = struct.unpack_from("<4Q", blob)
    meta = blob[32:179]
    before, cut, trial, advanced = (blob[i:i+size] for i in range(179, len(blob), size))
    length = int.from_bytes(meta[107:111], "little")
    old_length = int.from_bytes(meta[67:71], "little")
    if (not 0 < initial < installed < restored < promoted or meta[:2] != bytes([0, rt])
            or length != len(raw) or meta[115:] != hashlib.sha256(raw).digest()
            or not length < old_length <= layout_probe.LIMIT
            or meta[75:107] != hashlib.sha256(before[:old_length]).digest()
            or trial[:layout_probe.LIMIT] != advanced[:layout_probe.LIMIT]
            or trial[0x62000:0x64000] == advanced[0x62000:0x64000]
            or trial[:length] != raw or any(x != 255 for x in trial[length:layout_probe.LIMIT])
            or cut[:layout_probe.LIMIT] in (before[:layout_probe.LIMIT], trial[:layout_probe.LIMIT])):
        raise ValueError("missing independent installation, shortened tail or interrupted state")
    for state in (cut, trial, advanced):
        if state[0x20000:0x62000] != before[0x20000:0x62000] or state[0x64000:] != before[0x64000:]:
            raise ValueError("installer changed a copy, envelope or receive journal")
    return dict(length=length, sha256=meta[115:].hex(), prior_length=old_length, prior_sha256=meta[75:107].hex(),
                profiles=["debug", "release"], issued=[initial, installed, restored, promoted],
                resume=4096, trial=4, isolated_cut=True), (meta, before, cut, trial, advanced)


def replay(work, loader, snapshots):
    """Eight bytes at zero model ROM selecting the protected loader only."""
    from elftools.elf.elffile import ELFFile
    spec = importlib.util.spec_from_file_location(
        "model", uart_probe.ROOT / "devices/firmware/mh1902t-bringup/check.py")
    model = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(model)
    elf = ELFFile(io.BytesIO(loader))
    reset = elf.get_section_by_name(".vectors").data()[:8]
    image = work / "loader.elf"
    image.write_bytes(loader)
    header = work / "rom-entry.bin"
    header.write_bytes(reset)
    side = work / "trust.bin"
    medium = work / "snapshot.bin"
    meta, published, interrupted, trial, advanced = snapshots
    passed = layout_probe.PASS + " ota"
    prior = passed.replace("layout", "stable")
    cases = []

    def check(name, mode, memory, expect, *, corrupt=None, inputs=meta):
        side.write_bytes(bytes([mode]) + inputs[1:])
        if corrupt is not None:
            memory = memory[:corrupt] + bytes([memory[corrupt] ^ 1]) + memory[corrupt+1:]
        medium.write_bytes(memory)
        result = model.simulate(image,
                                "-device", f"loader,file={header},addr=0,force-raw=on",
                                "-device", f"loader,file={side},addr={MODEL + 0x80000},force-raw=on",
                                "-device", f"loader,file={medium},addr={MODEL + ORIGIN},force-raw=on")
        target = (int(expect.startswith("STOP ")), [expect])
        if result != target:
            raise ValueError(f"unexpected boot handoff for {name}: {result}, expected {target}")
        cases.append(name)

    check("install", 0, published, passed)
    check("resume", 0, interrupted, passed)
    check("unconfirmed", 1, trial, prior)
    check("confirmed", 2, published, passed)
    check("await-anchor", 3, advanced, passed)
    check("cold-advanced", 4, advanced, passed)
    check("repair-advanced", 4, advanced, passed, corrupt=256)
    check("early-anchor", 4, trial, "STOP identity")
    check("damaged-advanced-copy", 4, advanced[:256] + bytes([advanced[256] ^ 1]) + advanced[257:],
          "STOP digest", corrupt=0x20000 + 256)
    check("abandoned", 1, interrupted, prior)
    check("lost-launch-marker", 1, trial, prior, corrupt=0x63000 + 260)
    check("vectors", 0, published, "STOP vectors", corrupt=0x20000 + 4)
    check("signature", 0, published, "STOP identity", corrupt=0x65000 + 85)
    check("candidate", 0, published, "STOP digest", corrupt=0x20000 + 256)
    check("fallback", 1, trial, "STOP digest", corrupt=0x40000 + 256)
    check("journal", 1, trial, "STOP journal", corrupt=0x63000 + 52)
    check("target", 0, published, "STOP identity", inputs=bytes([0, 3 - meta[1]]) + meta[2:])
    return cases


def verify_lock():
    """The isolated consumer must not silently drift to different crates."""
    import tomllib
    packages = tomllib.loads((uart_probe.ROOT / "devices/Cargo.lock").read_text())["package"]
    pins = {(p["name"], p["version"], p.get("source"), p.get("checksum")) for p in packages}
    for entry in tomllib.loads((SOURCE / "boot.lock").read_text())["package"]:
        if "source" in entry and (entry["name"], entry["version"], entry["source"], entry.get("checksum")) not in pins:
            raise ValueError("unreviewed external loader dependency")


def run(out=None):
    before = check_product.fingerprint()
    verify_lock()
    if out is not None:
        out = out.resolve()
        if out.is_relative_to(uart_probe.ROOT) or out.exists():
            raise ValueError("choose a new evidence directory outside the checkout")
    rows = {}
    files = {}
    with tempfile.TemporaryDirectory(prefix="mf-boot-") as folder:
        root = Path(folder).resolve()
        work, apps = root / "loader", root / "apps"
        prepare(work)
        cargo(work, "fmt", "--", "--check")
        cargo(work, "clippy", "--frozen", "--bin", "exercise", "--", "-D", "warnings")
        layout_probe.run(apps, TARGET + ORIGIN, ota=True, model_base=MODEL + ORIGIN)
        checked = json.loads((apps / "report.json").read_text())
        if tuple(checked["source"]) != before or checked["kernel"] != doctor.KERNEL:
            raise ValueError("app evidence belongs to a different source")
        for base, name in ((TARGET, "target"), (MODEL, "mps2")):
            simulation = base == MODEL
            loader, row = build(work, simulation)
            files[f"loader-{name}.elf"] = loader
            rows[f"loader-{name}"] = row
            for rt in ("bare", "freertos"):
                key = f"{name}-{rt}"
                blob = (apps / (key + ".elf")).read_bytes()
                app = checked["images"][key]
                if (app["vtor"] != base + ORIGIN or app["sha256"] != hashlib.sha256(blob).hexdigest()
                        or app["runtime"] != rt or app["image_limit"] != layout_probe.LIMIT):
                    raise ValueError("wrong application for handoff")
                receipt, snapshots = exercise(work, blob, app, base, rt)
                if simulation:
                    receipt["qemu"] = replay(work, loader, snapshots)
                elif receipt["sha256"] != app["ota_lma"]["sha256"]:
                    raise ValueError("stage 3 and stage 4 payloads disagree")
                rows[key] = receipt
                print(key, json.dumps(receipt, sort_keys=True), flush=True)
        if ((work / "Cargo.lock").read_bytes() != (SOURCE / "boot.lock").read_bytes()
                or check_product.fingerprint() != before or not doctor.kernel(doctor.kernel_path())):
            raise ValueError("loader dependencies or framework inputs changed")
        if out is not None:
            out.mkdir(mode=0o700)
            shutil.copytree(apps, out / "apps")
            for name, data in files.items():
                (out / name).write_bytes(data)
            (out / "report.json").write_text(json.dumps(
                dict(source=before, kernel=doctor.KERNEL, results=rows), indent=2) + "\n")
    print("PASS MH1902T boot: fixed execution, interrupted install, health and rollback, two runtimes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="new external directory for synthetic reports and ELF files")
    run(parser.parse_args().out)
