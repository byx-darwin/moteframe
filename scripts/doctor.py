"""Read-only prerequisite checks. No fetch, installation, compiler builds or device access."""
import argparse
import importlib.metadata
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

if sys.version_info < (3, 11):
    sys.exit("Python >= 3.11 required. Use make doctor PYTHON=/path/to/python3.11")

ROOT = Path(__file__).resolve().parents[1]
KERNEL = "0adc196d4bd52a2d91102b525b0aafc1e14a2386"
NIGHTLY = "nightly-2026-05-12"


def output(*args):
    env = dict(os.environ, RUSTUP_AUTO_INSTALL="0", CARGO_NET_OFFLINE="true",
               RUSTUP_NO_UPDATE_CHECK="1", GIT_OPTIONAL_LOCKS="0")
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"):
        env.pop(name, None)
    try:
        return subprocess.check_output(args, cwd=ROOT, env=env, stderr=subprocess.DEVNULL,
                                       text=True, timeout=60).strip()
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return None


def kernel_path():
    return Path(os.environ.get("FREERTOS_KERNEL_DIR", ROOT/"devices/target/fr8029d-freertos/kernel")).resolve()


def kernel(folder):
    git = ("git", "--no-replace-objects", "-C", str(folder))
    top = output(*git, "rev-parse", "--show-toplevel")
    return (bool(top) and Path(top).resolve() == folder.resolve()
            and all((folder/f).is_file() for f in ("tasks.c", "list.c", "include/FreeRTOS.h",
                                                   "portable/GCC/ARM_CM3/port.c",
                                                   "portable/GCC/ARM_CM33_NTZ/non_secure/port.c"))
            and output(*git, "rev-parse", "HEAD") == KERNEL
            and output(*git, "status", "--porcelain=v1", "--untracked-files=all", "--ignored=matching") == "")


def checks():
    import tomllib
    yield "Python >= 3.11 without -O", sys.version_info >= (3, 11) and not sys.flags.optimize
    for tool in ("make", "git", "clang", "ar", "rustup", "cargo", "cargo-deny", "gitleaks"):
        yield tool, bool(shutil.which(tool))
    version = tomllib.loads((ROOT/"rust-toolchain.toml").read_text())["toolchain"]["channel"]
    rust = (output("rustc", "--version") or "").startswith(f"rustc {version} ")
    yield f"Rust {version}", rust
    components = (output("rustup", "component", "list", "--installed") or "").splitlines()
    for tool in ("clippy", "rustfmt"):
        yield tool, any(line.startswith(tool+"-") for line in components)
    targets = (output("rustup", "target", "list", "--installed") or "").splitlines()
    for target in ("thumbv8m.main-none-eabi", "thumbv7m-none-eabi"):
        yield target, target in targets
    yield "pyelftools 0.32", python_module("pyelftools", "0.32", "elftools.elf.elffile")
    yield "clean FreeRTOS-Kernel V11.2.0 (FREERTOS_KERNEL_DIR)", kernel(kernel_path())
    cargo = Path(os.environ.get("CARGO_HOME", Path.home()/".cargo"))
    yield "cached advisory database", any((cargo/"advisory-dbs").glob("*/crates/*/RUSTSEC-*.md"))
    manifests = [ROOT/"Cargo.toml", ROOT/"devices/Cargo.toml", ROOT/"devices/runtimes/Cargo.toml",
                 *sorted(ROOT.glob("devices/firmware/*/Cargo.toml")), *sorted(ROOT.glob("examples/*/Cargo.toml"))]
    for manifest in manifests:
        ok = rust and bool(output("cargo", "metadata", "--frozen", "--format-version", "1",
                                  "--all-features", "--manifest-path", str(manifest)))
        yield f"locked offline dependencies {manifest.relative_to(ROOT)}", ok


def python_module(package, version, module):
    try:
        return importlib.metadata.version(package) == version and output(sys.executable, "-B", "-c", "import "+module) == ""
    except importlib.metadata.PackageNotFoundError:
        return False


def versions():
    versions = {"python": ".".join(map(str, sys.version_info[:3]))}
    for tool in ("rustc", "cargo", "clang"):
        version = output(tool, "--version")
        match = version and re.search(r"\b\d+\.\d+\.\d+\b", version.splitlines()[0])
        if not match:
            raise ValueError("unverified tool version")
        versions[tool] = match[0]
    return versions


OPTIONAL = ("Unicorn 2.1.4", "RISC-V", "QEMU mps2-an385", f"{NIGHTLY} Miri + rust-src")


def extras():
    yield OPTIONAL[0], python_module("unicorn", "2.1.4", "unicorn")
    yield OPTIONAL[1], "riscv32imac-unknown-none-elf" in (output("rustup", "target", "list", "--installed") or "").splitlines()
    yield OPTIONAL[2], "mps2-an385" in (output("qemu-system-arm", "-machine", "help") or "")
    tools = (output("rustup", "toolchain", "list") or "").splitlines()
    installed = any(t.startswith(NIGHTLY+"-") for t in tools)
    components = (output("rustup", "component", "list", "--installed", "--toolchain", NIGHTLY) or "").splitlines() if installed else []
    yield OPTIONAL[3], "rust-src" in components and any(t.startswith("miri-") for t in components)


def check(strict=False, *, deferred=None):
    success = True
    for label, present in checks():
        print("OK" if present else "MISSING", label, file=sys.stderr)
        success &= present
    for label, present in extras():
        print("OK" if present else ("MISSING" if strict else "DEFERRED"), label, file=sys.stderr)
        if not present and deferred is not None:
            deferred.append(label)
        success &= present or not strict
    return success


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strict", action="store_true", help="also require the device model and Miri prerequisites")
    sys.exit(0 if check(parser.parse_args().strict) else 1)
