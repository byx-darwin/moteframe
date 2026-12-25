"""Host-only synthetic SDK switch, sanitizer and isolated Miri probes."""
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("native", "miri", "sanitize"))
    sdk_switch(parser.parse_args().mode)
