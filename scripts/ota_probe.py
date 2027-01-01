"""Offline durable OTA specialization of the independent dual-UART consumer."""
import hashlib
import io
import json
import shutil
import subprocess

from scripts import uart_probe

PACKAGE = uart_probe.ROOT / "devices/crates/moteframe-ota"
STAGE = 0x01050000
SECTOR = 4096
STACK = 32768  # includes 16 KiB synthetic NOR on the foreground/worker stack
FAULTS = ("FAIL OTA digest", "FAIL OTA uncertain", "FAIL OTA identity")


def validate(base, limit):
    """The host stages a full application followed by two journal sectors."""
    if base % SECTOR or (base < STAGE + limit + 2 * SECTOR and base + limit > STAGE):
        raise ValueError("unaligned OTA origin or overlap with candidate/journal")


def prepare(work, origin, substitute):
    """Use public packages, no reference sources and no private board layout."""
    manifest = work / "Cargo.toml"
    source = json.dumps(str(PACKAGE), ensure_ascii=False)
    dep = f'moteframe-ota = {{path={source},version="=0.1.0",default-features=false,features=["durable"]}}'
    manifest.write_text(substitute(manifest.read_text(), "[dependencies]", "[dependencies]\n" + dep)
                        + '\n[[bin]]\nname="candidate"\npath="src/host.rs"\n')
    source = uart_probe.SOURCE
    shutil.copyfile(source / "ota.lock", work / "Cargo.lock")
    src = work / "src"
    for name in ("ota.rs", "ota_port.rs"):
        shutil.copyfile(source / name, src / name)
    shutil.copyfile(source / "ota_host.rs", src / "host.rs")
    arm = substitute((source / "ota_arm.rs").read_text(), "0x0101_0000", f"0x{origin:08x}")
    (src / "layout/candidate.rs").write_text(arm)
    main = src / "main.rs"
    main.write_text(substitute(main.read_text(), "mod layout;", "mod layout;\nmod ota;\nmod ota_port;"))
    layout = src / "layout.rs"
    code = substitute(layout.read_text(), "mod nor;", "mod candidate;\nmod nor;")
    code = substitute(code, "    peripherals::exercise();", "    peripherals::exercise();\n    candidate::run();")
    layout.write_text(substitute(code, r"adc i2c\n", r"adc i2c ota\n"))
    build = work / "build.rs"
    code = substitute(build.read_text(), "__stack_top - 2048", "__stack_top - @MSP@")
    script = "    let script = PathBuf"
    stack = f"""    #[cfg(feature = "freertos")]
    const MSP: &str = "2048";
    #[cfg(not(feature = "freertos"))]
    const MSP: &str = "{STACK}";
    let memory = policy.replace("@MSP@", MSP);
    let policy = memory.as_str();
"""
    code = substitute(code, script, stack + script)
    build.write_text(code)


def worker(work, substitute):
    policy = work / "policy/policy.c"
    policy.write_text(substitute(policy.read_text(), "(void *)&task, 1, 256)", f"(void *)&task, 1, {STACK // 4})"))


def graph():
    array = ["generic-array v0.14.7|more_lengths", "typenum v1.20.1|"]
    return [
        f"moteframe-ota v0.1.0 ({PACKAGE})|durable,sha256", "sha2 v0.10.9|", "cfg-if v1.0.5|",
        "digest v0.10.7|block-buffer,core-api,default", "block-buffer v0.10.4|", *array,
        "crypto-common v0.1.7|", *array, "typenum v1.20.1|",
    ]


def payload(blob, origin, row):
    """Recover all LMA bytes from a previously checked ELF."""
    from elftools.elf.elffile import ELFFile
    raw = bytearray(b"\xff" * row["image_span"])
    loaded = 0
    for segment in ELFFile(io.BytesIO(blob)).iter_segments():
        if segment["p_type"] == "PT_LOAD" and segment["p_filesz"]:
            offset = segment["p_paddr"] - origin
            data = segment.data()
            if offset < 0 or offset + len(data) > len(raw):
                raise ValueError("target load outside approved candidate")
            raw[offset:offset + len(data)] = data
            loaded += len(data)
    if loaded != row["load_bytes"]:
        raise ValueError("incomplete OTA payload")
    return bytes(raw)


def host(work, env, blob, origin, row):
    """Stream the inspected target's raw LMA bytes via stdin. Do not emit an image file."""
    raw = payload(blob, origin, row)
    digest = hashlib.sha256(raw).hexdigest()
    local = dict(env)
    local.pop("FREERTOS_KERNEL_DIR", None)
    args = ["--frozen", "--bin", "candidate"]
    subprocess.run(["cargo", "clippy", *args, "--", "-D", "warnings"], cwd=work, env=local,
                   check=True, capture_output=True, timeout=180)
    counts = []
    for profile in ([], ["--release"]):
        result = subprocess.run(["cargo", "run", *args, *profile, "--", str(origin)],
                                cwd=work, env=local, input=raw, capture_output=True, check=True, timeout=180)
        sha, size, issued, steps = result.stdout.decode("ascii").split()
        if sha != digest or int(size) != len(raw):
            raise ValueError("candidate length or SHA-256 mismatch")
        counts.append((int(issued), int(steps)))
    if counts[0] != counts[1] or not 0 < counts[0][0] < counts[0][1]:
        raise ValueError("inconsistent OTA replay")
    return dict(bytes=len(raw), sha256=digest, issued=counts[0][0], polls=counts[0][1],
                profiles=["debug", "release"], resume=SECTOR, candidate=STAGE)
