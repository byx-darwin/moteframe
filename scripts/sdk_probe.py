"""Host-only SDK header, synthetic switch, sanitizer and isolated Miri probes."""
import argparse
import hashlib
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PROBES = ROOT / "scripts/probes"
BUILD = r'''
use std::{env, process::Command};
fn main() {
    for key in ["SDK_DIR", "ABI", "LIB_DIR", "SANITIZE"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let dir = env::var("SDK_DIR").unwrap();
    let expected = env::var("ABI").unwrap();
    let library = env::var("LIB_DIR").unwrap();
    println!("cargo:rerun-if-changed={dir}/sdk.h");
    println!("cargo:rerun-if-changed=ffi.c");
    let mut cc = Command::new("clang");
    cc.args(["-std=c11", "-Werror", "-I", &dir, "-c", "ffi.c", "-o", "probe.o"]);
    let profile = env::var("PROFILE").unwrap();
    match profile.as_str() {
        "debug" => cc.args(["-O0", "-UNDEBUG", "-DPROBE_RELEASE=0"]),
        "release" => cc.args(["-O2", "-DNDEBUG", "-DPROBE_RELEASE=1"]),
        _ => panic!("unexpected profile"),
    };
    println!("cargo:rustc-env=PROBE_PROFILE={profile}");
    cc.arg(format!("-DEXPECT={expected}"));
    if env::var("SANITIZE").unwrap() == "1" {
        cc.args(["-DSANITIZED", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"]);
    }
    let status = cc.status().unwrap();
    assert!(status.success());
    let archive = Command::new("ar").args(["rcs", &format!("{dir}/libsample.a"), "probe.o"])
        .status().unwrap();
    assert!(archive.success());
    println!("cargo:rustc-link-search=native={}/{library}",env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rustc-link-lib=static=sample");
    println!("cargo:rustc-env=EXPECTED_ABI={expected}");
}
'''


def outcome(result, expected=None, error=None, profile="host"):
    rc, out, err = result.returncode, result.stdout, result.stderr
    if error == "stale ABI":
        # Match the compiler diagnostic, never echoed source or a cargo panic.
        accepted = (rc == 101 and not out and
                    re.search(r"ffi\.c:\d+:\d+: error: static assertion failed[^\n]*stale ABI", err)
                    and not any(x in err for x in ("Sanitizer", "runtime error:")))
    elif error == "stale object":
        accepted = rc == 42 and not out and err == "stale object before read\n"
    else:
        accepted = error is None and rc == 0 and out.strip() == expected and (not err or profile == "miri")
    if not accepted:
        # Treat tool output as private. Only log known stage names and status.
        stage = {None: "run", "stale ABI": "header", "stale object": "library"}.get(error, "unknown")
        raise ValueError(f"SDK probe failed ({profile}, {stage}, exit {rc})")


def native(work, env, sanitize):
    shutil.copyfile(PROBES / "ffi.c", work / "ffi.c")
    (work / "build.rs").write_text(BUILD)
    for n in (1, 2):
        (work / str(n)).mkdir()
        (work / str(n) / "sdk.h").write_text(f"#define ABI {n}\n#define TICK {100*n}\n")
    env["RUSTUP_TOOLCHAIN"] = subprocess.check_output(
        ["rustup", "show", "active-toolchain"], cwd=ROOT, text=True, timeout=30).split()[0]
    env["SANITIZE"] = str(int(sanitize))
    if sanitize:
        env["RUSTFLAGS"] = "-C linker=clang -C default-linker-libraries=yes -C link-arg=-fsanitize=address,undefined"
        env["UBSAN_OPTIONS"] = "halt_on_error=1"
        env["ASAN_OPTIONS"] = "halt_on_error=1:detect_leaks=0"
    for profile, flags in (("debug", []), ("release", ["--release"])):
        history = []
        for header, abi, library, error in ((1, 1, 1, None), (2, 2, 2, None),
                                             (1, 2, 2, "stale ABI"), (2, 2, 1, "stale object"),
                                             (1, 1, 1, None)):
            env.update(SDK_DIR=str(header), ABI=str(abi), LIB_DIR=str(library))
            result = subprocess.run(["cargo", "run", "--offline", "--quiet", *flags],
                                    cwd=work, env=env, capture_output=True, text=True, timeout=120)
            outcome(result, expected=f"{abi} {100*abi} 1", error=error, profile=profile)
            if not error:
                history.append(hashlib.sha256((work / "probe.o").read_bytes()).digest())
        if history[0] == history[1] or history[0] != history[2]:
            raise ValueError("SDK object failed A/B/A comparison")
        print(profile, "A/B/A C linkage and callback verified, stale header and library rejected",
              "(C ASan + UBSan)" if sanitize else "")


def sdk_switch(mode="native"):
    with tempfile.TemporaryDirectory(prefix="mf-sdk-") as tmp:
        work = Path(tmp)
        env = dict(os.environ, CARGO_TARGET_DIR=str(work / "target"), CARGO_NET_OFFLINE="true")
        for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET"):
            env.pop(name, None)
        for key in list(env):
            if key.startswith(("CARGO_PROFILE_DEV_", "CARGO_PROFILE_RELEASE_")):
                del env[key]
        (work / "src").mkdir()
        (work / "Cargo.toml").write_text('[workspace]\n[package]\nname="switch-probe"\n'
                                        'version="0.1.0"\nedition="2024"\n')
        shutil.copyfile(PROBES / "ffi.rs", work / "src/main.rs")
        shutil.copyfile(ROOT / "devices/crates/moteframe-services/src/resources.rs",
                        work / "src/resources.rs")
        if mode == "miri":
            env["MIRIFLAGS"] = "-Zmiri-strict-provenance"
            result = subprocess.run(["rustup", "run", "nightly-2026-05-12", "cargo", "miri", "run", "--offline"],
                                    cwd=work, env=env, capture_output=True, text=True, timeout=300)
            outcome(result, expected="1 100 1", profile="miri")
            print("Miri verified Rust callback and resource ownership")
        else:
            native(work, env, mode == "sanitize")
    if __package__:
        from .assurance import receipt
    else:
        from assurance import receipt
    receipt(mode)


# A deliberately small, read-only SDK contract for the MH1902T Cortex-M3 port.
# Keep inputs private. Never search a supplier tree for executable build steps.
HEADERS = (
    "Libraries/CMSIS/Include/core_cm3.h",
    "Libraries/CMSIS/Include/core_cmInstr.h",
    "Libraries/CMSIS/Include/core_cmFunc.h",
    "Libraries/Device/MegaHunt/mhscpu/Include/mhscpu.h",
    "Libraries/Device/MegaHunt/mhscpu/Include/system_mhscpu.h",
    "Libraries/MHSCPU_Driver/inc/mhscpu_uart.h",
)
FLAGS = ("-target", "thumbv7m-none-eabi", "-ffreestanding", "-std=c11",
         "-fsyntax-only", "-Werror", "-x", "c")
UART_PROBE = rb"""
#include "mhscpu_uart.h"
_Static_assert(UART0_BASE == 0x40016000u, "base");
#define UART_REG(member, offset) _Static_assert(\
    __builtin_offsetof(UART_TypeDef, member) == offset && \
    sizeof(((UART_TypeDef *)0)->member) == 4, #member)
UART_REG(OFFSET_0.RBR, 0);
UART_REG(OFFSET_0.THR, 0);
UART_REG(OFFSET_0.DLL, 0);
UART_REG(OFFSET_4.DLH, 4);
UART_REG(OFFSET_4.IER, 4);
UART_REG(LCR, 12);
UART_REG(LSR, 20);
_Static_assert(_Generic(&UART_SendData, void (*)(UART_TypeDef *, uint8_t): 1, default: 0), "tx");
_Static_assert(_Generic(&UART_ReceiveData, uint8_t (*)(UART_TypeDef *): 1, default: 0), "rx");
"""


def snapshot(base):
    if not base.is_absolute() or base.resolve() != base or base == ROOT or ROOT in base.parents:
        raise ValueError("expected private SDK outside checkout")
    data = {}
    digest = hashlib.sha256()
    for name in HEADERS:
        path = base / name
        if path.resolve() != path or not path.is_file() or not 0 < path.stat().st_size <= 2**20:
            raise ValueError("missing or unsupported SDK input")
        content = path.read_bytes()
        digest.update(name.encode() + b"\0" + hashlib.sha256(content).digest())
        data[path.name] = content
    return digest.hexdigest(), data


def compile_headers(data):
    compiler = shutil.which("clang")
    if not compiler:
        raise ValueError("missing clang")
    # Drop user include paths and tool overrides. Use the same immutable bytes
    # that were hashed, with no supplier makefiles, binaries or linker scripts.
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory).resolve()
        if ROOT == work or ROOT in work.parents:
            raise ValueError("need external scratch directory")
        for name, content in data.items():
            (work / name).write_bytes(content)
        result = subprocess.run([compiler, *FLAGS, "-"], cwd=work, input=UART_PROBE,
                                env={"PATH": os.defpath}, capture_output=True, timeout=30)
        if result.returncode:
            raise ValueError("SDK UART ABI check failed")
    return hashlib.sha256(Path(compiler).read_bytes()).hexdigest()


def verify_headers(base, expected):
    actual, data = snapshot(base)
    if actual != expected:
        raise ValueError("SDK snapshot changed")
    return compile_headers(data)


def local_sdk(fingerprint):
    try:
        base = Path(os.environ.get("MF_SDK_ROOT", ""))
        if fingerprint:
            print("MH1902T header candidate SHA-256", snapshot(base)[0], "(not verified)")
            return
        version = os.environ.get("MF_SDK_VERSION", "")
        digest = os.environ.get("MF_SDK_SHA256", "")
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", version):
            raise ValueError("expected a public version label")
        compiler = verify_headers(base, digest)
        print("MH1902T UART header ABI verified", version, digest, "clang", compiler, *FLAGS)
        print("Not tested: vendor linkage, runtime behavior and hardware")
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
        raise SystemExit("Local SDK unverified: check private inputs, version, pin, Clang and UART ABI") from None


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("native", "miri", "sanitize", "headers", "fingerprint"))
    mode = parser.parse_args().mode
    if mode in ("headers", "fingerprint"):
        local_sdk(mode == "fingerprint")
    else:
        sdk_switch(mode)
