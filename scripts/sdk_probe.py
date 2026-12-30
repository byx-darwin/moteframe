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


# Read-only ABI checks for the MH1902T Cortex-M3 reference routes.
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
_Static_assert(UART1_BASE == 0x40017000u && UART1_IRQn == 6, "UART1 route");
_Static_assert(UART2_BASE == 0x40015000u && UART2_IRQn == 29, "UART2 route");
_Static_assert(UART_LCR_DLAB == 0x80, "UART divisor bank");
_Static_assert(UART_FIFO_DEPTH == 16 && UART_USR_TFNF == 2 && UART_USR_BUSY == 1, "UART1 FIFO");
_Static_assert(UART_LSR_DR == 1 && UART_LSR_TEMT == 64, "line status");
_Static_assert((UART_LSR_OE | UART_LSR_PE | UART_LSR_FE | UART_LSR_BI | UART_LSR_PFE) == 0x9e,
    "receive errors");
_Static_assert(UART_IT_RX_RECVD == 1 && UART_IT_TX_EMPTY == 2 && UART_IT_LINE_STATUS == 4, "IER");
_Static_assert(UART_IT_ID_NO_INTERRUPT == 1 && UART_IT_ID_TX_EMPTY == 2 &&
    UART_IT_ID_RX_RECVD == 4 && UART_IT_ID_LINE_STATUS == 6 && UART_IT_ID_CHAR_TIMEOUT == 12, "IIR");
#define UART_REG(member, offset) _Static_assert(\
    __builtin_offsetof(UART_TypeDef, member) == offset && \
    sizeof(((UART_TypeDef *)0)->member) == 4, #member)
UART_REG(OFFSET_0.RBR, 0);
UART_REG(OFFSET_0.THR, 0);
UART_REG(OFFSET_0.DLL, 0);
UART_REG(OFFSET_4.DLH, 4);
UART_REG(OFFSET_4.IER, 4);
UART_REG(OFFSET_8.IIR, 8);
UART_REG(OFFSET_8.FCR, 8);
UART_REG(LCR, 12);
UART_REG(LSR, 20);
UART_REG(USR, 124);
UART_REG(SFE, 152);
_Static_assert(_Generic(&UART_SendData, void (*)(UART_TypeDef *, uint8_t): 1, default: 0), "tx");
_Static_assert(_Generic(&UART_ReceiveData, uint8_t (*)(UART_TypeDef *): 1, default: 0), "rx");
"""


# Additional register layouts are in the same pinned device header. Use the
# port's selected routes only (timer channel 0 for IRQ, channel 4 for PWM).
PERIPHERAL_PROBE = rb"""
#define BASE(name, value) _Static_assert(name##_BASE == (value), #name)
#define REG(type, member, offset, width) _Static_assert(\
    __builtin_offsetof(type##_TypeDef, member) == (offset) && \
    sizeof(((type##_TypeDef *)0)->member) == (width), #type "." #member)
#define COUNT(type, array, needed) _Static_assert(\
    sizeof(((type##_TypeDef *)0)->array) / sizeof(((type##_TypeDef *)0)->array[0]) >= (needed), #array)
BASE(GPIO, 0x4001d000u);
/* The SDK also defines GPIO as a pointer macro after declaring the array. */
#undef GPIO
COUNT(GPIO_MODULE, GPIO, 4);
COUNT(GPIO_MODULE, ALT, 4);
REG(GPIO_MODULE, GPIO[0].IODR, 0, 4);
REG(GPIO_MODULE, GPIO[0].BSRR, 4, 4);
REG(GPIO_MODULE, GPIO[0].OEN, 8, 4);
REG(GPIO_MODULE, GPIO[0].PUE, 12, 4);
REG(GPIO_MODULE, GPIO[3].IODR, 48, 4);
REG(GPIO_MODULE, ALT[0], 0x180, 4);
REG(GPIO_MODULE, GPIO[2].OEN, 0x28, 4);
REG(GPIO_MODULE, GPIO[2].PUE, 0x2c, 4);
REG(GPIO_MODULE, ALT[2], 0x188, 4);
REG(GPIO_MODULE, ALT[3], 0x18c, 4);

BASE(TIMM0, 0x40013000u);
COUNT(TIM_Module, TIM, 5);
COUNT(TIM_Module, TIM_ReloadCount, 5);
_Static_assert(TIM0_0_IRQn == 9, "timer interrupt");
REG(TIM_Module, TIM[0].LoadCount, 0, 4);
REG(TIM_Module, TIM[0].ControlReg, 8, 4);
REG(TIM_Module, TIM[0].EOI, 12, 4);
REG(TIM_Module, TIM[0].IntStatus, 16, 4);
REG(TIM_Module, TIM[4].LoadCount, 0x50, 4);
REG(TIM_Module, TIM[4].ControlReg, 0x58, 4);
REG(TIM_Module, TIM_ReloadCount[4], 0xc0, 4);

BASE(I2C0, 0x40011000u);
REG(I2C, IC_CON, 0, 4);
REG(I2C, IC_TAR, 4, 4);
REG(I2C, IC_DATA_CMD, 0x10, 4);
REG(I2C, IC_SS_SCL_HCNT, 0x14, 4);
REG(I2C, IC_SS_SCL_LCNT, 0x18, 4);
REG(I2C, IC_INTR_MASK, 0x30, 4);
REG(I2C, IC_RAW_INTR_STAT, 0x34, 4);
REG(I2C, IC_CLR_INTR, 0x40, 4);
REG(I2C, IC_ENABLE, 0x6c, 4);
REG(I2C, IC_STATUS, 0x70, 4);
REG(I2C, IC_SDA_HOLD, 0x7c, 4);
REG(I2C, IC_TX_ABRT_SOURCE, 0x80, 4);
REG(I2C, IC_ENABLE_STATUS, 0x9c, 4);
REG(I2C, IC_FS_SPKLEN, 0xa0, 4);

BASE(SPIM0, 0x4001a000u);
REG(SPI, CTRLR0, 0, 2);
_Static_assert(_Generic(((SPI_TypeDef *)0)->CTRLR0, unsigned short: 1, default: 0), "SPI halfword");
REG(SPI, SSIENR, 8, 4);
REG(SPI, SER, 0x10, 4);
REG(SPI, BAUDR, 0x14, 4);
REG(SPI, SR, 0x28, 4);
REG(SPI, IMR, 0x2c, 4);
REG(SPI, RISR, 0x34, 4);
REG(SPI, DR, 0x60, 4);

BASE(WDG, 0x4001c000u);
REG(WDT, WDT_CR, 0, 4);
REG(WDT, WDT_CRR, 12, 4);
REG(WDT, WDT_RLD, 0x1c, 4);

BASE(ADC, 0x40014000u);
REG(ADC, ADC_CR1, 0, 4);
REG(ADC, ADC_SR, 4, 4);
REG(ADC, ADC_FIFO, 8, 4);
REG(ADC, ADC_DATA, 12, 4);
REG(ADC, ADC_CR2, 0x18, 4);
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
        result = subprocess.run([compiler, *FLAGS, "-"], cwd=work, input=UART_PROBE + PERIPHERAL_PROBE,
                                env={"PATH": os.defpath}, capture_output=True, timeout=30)
        if result.returncode:
            raise ValueError("SDK register or UART ABI check failed")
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
        print("MH1902T UART, GPIO, TIM, IRQ9, I2C, SPI, PWM, WDT and ADC header checks passed", version, digest, "clang", compiler, *FLAGS)
        print("Not tested: vendor linkage, runtime behavior and hardware")
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
        raise SystemExit("Local SDK unverified: check private inputs, version, pin, Clang and peripheral layout") from None


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("native", "miri", "sanitize", "headers", "fingerprint"))
    mode = parser.parse_args().mode
    if mode in ("headers", "fingerprint"):
        local_sdk(mode == "fingerprint")
    else:
        sdk_switch(mode)
