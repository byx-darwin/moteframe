"""Isolated offline SRAM diagnostic. No board, vendor tool or load path."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from scripts import check_product, doctor, layout_probe, uart_probe
from scripts.sram_cases import INPUT_BYTES, REPORT_BYTES, cases, check_report

CHIP = uart_probe.CHIP
TARGET = uart_probe.TARGET
SOURCE = uart_probe.ROOT / "scripts/probes/sram"


def check_graph(graph, work):
    expected = [f"sram-diagnostic v0.0.0 ({work})|",
                f"`-- mh1902t-chip v0.1.0 ({CHIP})|qspi-discovery,qspi-read"]
    if graph.splitlines() != expected:
        raise ValueError("unexpected diagnostic graph")


def prepare(work):
    work.mkdir()
    (work / "Cargo.toml").write_text(f"""[workspace]
[package]
name="sram-diagnostic"
edition="2024"
version="0.0.0"
publish=false
[dependencies]
mh1902t-chip={{path={json.dumps(str(CHIP))},version="=0.1.0",default-features=false,features=["qspi-discovery"]}}
[[bin]]
name="diagnostic"
path="main.rs"
[[bin]]
name="exercise"
path="exercise.rs"
[profile.release]
lto=true
codegen-units=1
opt-level="s"
panic="abort"
[lints.clippy]
undocumented_unsafe_blocks="deny"
""")
    for name in ("diagnostic.rs", "main.rs", "exercise.rs", "build.rs", "sram.x", "Cargo.lock"):
        shutil.copyfile(SOURCE / name, work / name)


def build(work, samples):
    env = layout_probe.environment(work, False)

    def cargo(*args, data=None):
        return subprocess.run(["cargo", *args], cwd=work, env=env, input=data,
                              stdout=subprocess.PIPE, check=True, timeout=120).stdout

    arm = ("--target", TARGET)
    for target, binary in (((), "exercise"), (arm, "diagnostic")):
        graph = cargo("tree", "--frozen", *target, "--charset", "ascii",
                      "--format", "{p}|{f}").decode()
        check_graph(graph, work)
        cargo("clippy", "--frozen", *target, "--bin", binary, "--release", "--", "-D", "warnings")

    packets = b"".join(item.request for item in samples)
    if len(packets) != len(samples) * INPUT_BYTES:
        raise ValueError("bad register fixture length")
    for profile in ((), ("--release",)):
        replies = cargo("run", "--frozen", *profile, "--bin", "exercise", data=packets)
        if len(replies) != len(samples) * REPORT_BYTES:
            raise ValueError("missing host report")
        for i, item in enumerate(samples):
            check_report(item, replies[i * REPORT_BYTES:(i + 1) * REPORT_BYTES])

    cargo("build", "--frozen", *arm, "--release", "--bin", "diagnostic")
    return (work / "target" / TARGET / "release/diagnostic").read_bytes()


def run(out=None):
    """Keep the application, writable backend and board tooling out of this graph."""
    from scripts import sram_image
    if not (doctor.python_module("pyelftools", "0.32", "elftools.elf.elffile")
            and doctor.python_module("unicorn", "2.1.4", "unicorn")):
        raise ValueError("prepare pyelftools 0.32 and Unicorn 2.1.4 offline")
    if out is not None:
        out = out.resolve()
        if out.is_relative_to(uart_probe.ROOT) or out.exists():
            raise ValueError("choose a new directory outside the checkout")
    before = check_product.fingerprint()
    suite = list(cases())
    with tempfile.TemporaryDirectory(prefix="mf-sram-") as base:
        work = Path(base).resolve() / "diagnostic"
        prepare(work)
        elf = build(work, suite)
    layout = sram_image.inspect(elf)
    rejected = sram_image.negative_cases(elf)
    guards = sram_image.guard_cases(elf, layout, suite[0])
    stack = {item.name: sram_image.replay(elf, layout, item) for item in suite}
    if not stack or len(stack) != len(suite) or not 0 < max(stack.values()) <= layout["stack"]:
        raise ValueError("incomplete Cortex-M3 replay")
    if before != check_product.fingerprint():
        raise ValueError("framework changed during SRAM diagnostic")
    report = dict(head=before[0], source_sha256=before[1], versions=doctor.versions(),
                  features=["qspi-discovery", "qspi-read"], target=TARGET, layout=layout,
                  elf_sha256=hashlib.sha256(elf).hexdigest(), rejected=rejected,
                  guards=guards, host=["debug", "release"], simulator="Unicorn 2.1.4 Cortex-M3",
                  simulated_msp_bytes=stack, hardware=False)
    if out is not None:
        out.mkdir(parents=True, exist_ok=False)
        (out / "diagnostic.elf").write_bytes(elf)
        (out / "report.json").write_text(json.dumps(report, sort_keys=True, indent=2) + "\n")
    print("offline SRAM", report["elf_sha256"], "load", layout["load"], "resident", layout["resident"],
          "MSP observed/reserved", max(stack.values()), layout["stack"], "host+ARM cases", len(suite),
          "ELF rejections", len(rejected), "access guards", len(guards))
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, help="optional new external directory for the model ELF and report")
    run(parser.parse_args().out)
