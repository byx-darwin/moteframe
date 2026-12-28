"""Offline CI profiles. Only fixed build commands and model checks, never a device."""
from collections import Counter
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile

if __package__:
    from . import profile_checks
else:
    import profile_checks

ROOT = Path(__file__).resolve().parents[1]
TARGET = "thumbv8m.main-none-eabi"
BOTH = ("bare", "freertos")
FOUR = ("bare-short", "bare-long", "freertos-short", "freertos-long")
PERIPHERALS = ("bare-sram", "freertos-sram", "bare-flash", "freertos-flash")
# SHA-256 of sorted case names per suite (tab separator), suites in Cargo
# order (newline separator). Review the printed names before accepting drift.
CASES = {
    "short-tests": "5a5d03c66107decf662566eb2f4310021b02eece8d5c2e10290c02a0c6679cd0",
    "long-tests": "c7c37fc24339e6cb7a7915d0758fe5e858503bf4911a1f5ad5649f57144cea7e",
    "scheduler": "e981713d2ba7b5ca8459804919da71c5439ae5515d5fe1129ce4b3880131c3e7",
    "touch": "10bd2c95e25e08731eb16f9111ab0c424e82825d53b676969ee9647b3c0943bc",
    "m4": "55b6aad2de26b3f48be0ca8a6fc4386cc8fd7787e312a1e50bf2464d4618dcea",
    "heartbeat-tests": "fbbc60adee2f80854a12056dc2b32960e8e2107e466f90e1ce843e8258fd8193",
    "ota-tests": "2f6648e5dad6fc3338c222e010502e00c5e4fb3044a639fe218d4951372295a6",
    "chip-tests": "87e5afdae98e1d22c4ad340a511ca5254d6f889ff32ecf01f167e42cf5422ce0",
    "backend-tests": "40c52098f6e737347a314a84aa69b4cb444a73326e2c48211f1c49287797d49f",
    "map-tests": "6a2dbe6d8904d4da4590eee080db0da6d5a4402e701fa6772ec7402b53da7aa6",
    "product-tests": "5339b97e1c0d459a5f782792e73674f245b36ee72297754927573eabe7f75762",
    "pack-tests": "942f78a1f420a77f3ffb33c4e59e83962286ed5d48dddd99c69b2ea7e2af76d3",
}
CASE_NAMES = json.loads((ROOT / "scripts/probes/profile-tests.json").read_text())
SINGLES = {
    "fr8026d-chip": "gpio pwm timer0 touchkey saradc battery radio qspi boot-watchdog ota".split(),
    "fr802x-common": ("factory-trim gpio i2c pmu pwm timer0 touchkey trng saradc battery qspi "
                      "boot-watchdog radio-records radio-registers spi-master").split(),
}
STIG = "12 SRAM STIG replays passed (JEDEC/OTP, IRQ mask, ready and timeout)."
FORMAT = "--message-format=json-render-diagnostics"
EXPECTED = {
    "central": ("short-tests", "long-tests", "short-lint", "long-lint", "bare-clippy", "freertos-clippy"),
    "fr26": ("heartbeat-tests", "chip-link", "ota-tests", "chip-tests", "backend-tests",
             # Keep the evidence inventory independent of the execution loop.
             "fr8026d-chip/gpio", "fr8026d-chip/pwm", "fr8026d-chip/timer0", "fr8026d-chip/touchkey",
             "fr8026d-chip/saradc", "fr8026d-chip/battery", "fr8026d-chip/radio", "fr8026d-chip/qspi",
             "fr8026d-chip/boot-watchdog", "fr8026d-chip/ota",
             "fr802x-common/factory-trim", "fr802x-common/gpio", "fr802x-common/i2c", "fr802x-common/pmu",
             "fr802x-common/pwm", "fr802x-common/timer0", "fr802x-common/touchkey", "fr802x-common/trng",
             "fr802x-common/saradc", "fr802x-common/battery", "fr802x-common/qspi", "fr802x-common/boot-watchdog",
             "fr802x-common/radio-records", "fr802x-common/radio-registers", "fr802x-common/spi-master",
             *FOUR, "heartbeat", "i2c", "jedec", "full", "map-tests", "product-tests", "pack-tests",
             "provisioned", "boot", *("stig-"+key for key in FOUR)),
    "mic1": ("scheduler", *BOTH),
    "secure_gatt": FOUR,
    "touch": ("touch", *PERIPHERALS, "adv", "ota", "mic-sram", "mic-flash", "long-sram"),
    "m4": ("m4", *PERIPHERALS, "long-sram"),
}


def verify(name, rows):
    if len(set(rows)) != len(rows) or Counter(rows) != Counter(EXPECTED[name]):
        raise ValueError(f"incomplete or duplicate {name} profile evidence")


def case_digest(suites):
    return sha256("\n".join("\t".join(sorted(row)) for row in suites).encode()).hexdigest()


def tests(output, counts, key):
    if CASE_NAMES.keys() != CASES.keys() or key not in CASES or case_digest(CASE_NAMES[key]) != CASES[key]:
        raise ValueError(f"review {key} case inventory and checksum")
    expected = CASE_NAMES[key]
    suites, passed, differences = [], [], []
    for line in output.splitlines():
        match = re.fullmatch(r"test (.+) \.\.\. ok", line)
        if match:
            passed.append(match[1])
        elif line.startswith("test result:"):
            m = re.fullmatch(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;.*", line)
            if not m or len(passed) != int(m[1]):
                differences.append(f"suite {len(suites)+1} partial summary")
            suites.append(passed)
            passed = []
    for i in range(max(len(suites), len(expected))):
        if i >= len(suites) or i >= len(expected):
            differences.append(f"suite {i+1} {'missing' if i >= len(suites) else 'unexpected'} suite")
        actual = Counter(suites[i]) if i < len(suites) else Counter()
        wanted = Counter(expected[i]) if i < len(expected) else Counter()
        duplicates = sorted(k for k, n in actual.items() if n > 1)
        if actual != wanted or duplicates:
            differences.append(f"suite {i+1} missing {sorted(wanted-actual)} unexpected {sorted(actual-wanted)} "
                               f"duplicate {duplicates}")
    digest = case_digest(suites)
    if passed or not sum(counts) or tuple(map(len, suites)) != counts:
        differences.append(f"counts {list(map(len, suites))}, expected {counts}, trailing cases {passed}")
    if differences or digest != CASES[key]:
        raise ValueError(f"partial or changed {key} Rust cases: {differences}, observed SHA-256 {digest}")


def run(cwd, env, args, *, reject=None):
    print("+", *args, flush=True)
    result = subprocess.run(args, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT if reject else None, timeout=900)
    if reject:
        if result.returncode <= 0 or reject not in result.stdout:
            raise ValueError(f"expected build rejection: {reject}")
        print("rejected:", reject)
    else:
        if "--message-format=json-render-diagnostics" not in args:
            print(result.stdout, end="")
        result.check_returncode()
    return result.stdout


def artifact(output, path, features, group, key, kind="bin"):
    """Bind the receipt to the selected binary and resolved features."""
    messages = [json.loads(line) for line in output.splitlines()]
    bins = [m for m in messages if m.get("reason") == "compiler-artifact"
            and m["target"]["kind"] == [kind] and m["target"]["name"] == path.name]
    if (len(bins) != 1 or not set(features.split(",")) <= set(bins[0]["features"])
            or messages[-1] != {"reason": "build-finished", "success": True}):
        raise ValueError("wrong Cargo target, features or result")
    active = set(bins[0]["features"])
    expected = profile_checks.firmware_features(group, key)
    if key not in EXPECTED[group] or active != expected:
        raise ValueError(f"{group}/{key}: missing {sorted(expected-active)}, unexpected {sorted(active-expected)}")
    return bins[0]


def image(output, path, features, group, key):
    record = artifact(output, path, features, group, key)
    return linked(record, path, group, key)


def linked(record, path, group, key):
    if (record["executable"] != str(path) or record.get("fresh") is not False
            or record["profile"]["test"] or record["profile"]["debug_assertions"]):
        raise ValueError("expected a newly linked image at the requested path")
    blob = path.read_bytes()
    profile_checks.inspect(blob, group, key)
    return sha256(blob).hexdigest()


def cargo_unit(output, name, kind, folder):
    messages = [json.loads(line) for line in output.splitlines()]
    unit, = [m for m in messages if m.get("reason") == "compiler-artifact"
             and m["target"]["name"] == name and m["target"]["kind"] == [kind]]
    if (messages[-1] != {"reason": "build-finished", "success": True}
            or not unit["filenames"] or not all(Path(f).is_relative_to(folder) and Path(f).is_file()
                                                for f in unit["filenames"])):
        raise ValueError(f"missing {name} {kind} evidence")
    return unit


def maintenance(cwd, env, lab, work, rows):
    # Reuse the locked synthetic board map. Bind each replay directly to
    # the product of its own Cargo invocation without parsing shell traces.
    fixture = (cwd/"check_maintenance.sh").read_text()
    board, = re.findall(r"<<'MAP'\n(.+?)\nMAP\n", fixture, re.S)
    (lab/"map").write_text(board+"\n")
    env = env | dict(FR26_PRODUCT_MAP=str(lab/"map"), FR26_MAINTENANCE_CREDENTIAL_OFFSET="0x90000")
    for slot, start in (("a", 0x10002000), ("b", 0x10010000)):
        (lab/(slot+".bin")).write_bytes(struct.pack("<II", 0x20017ff8, start+0x111).ljust(0x110, b"\0")
                                      + b"\xfe\xe7" + bytes(512-0x112))

    def command(*args):
        return run(cwd, env, list(args))

    command("rustc", "--edition", "2024", "--test", "build/product_map.rs", "-o", str(lab/"map-tests"))
    for case, count, args in (
            ("map-tests", 1, [str(lab/"map-tests")]),
            ("product-tests", 4, "cargo test --locked --offline --no-default-features --features product-ota --lib".split()),
            ("pack-tests", 1, "cargo test --locked --offline --features product-tools --bin fr8026d-pack-manifests".split())):
        tests(command(*args), (count,), case)
        rows.append(case)
    out = lab/"provisioned"
    command("cargo", "run", "--locked", "--offline", "--release", "--features", "product-tools", "--bin",
            "fr8026d-pack-manifests", "--", str(lab/"a.bin"), str(lab/"b.bin"), "a", str(out))
    for name in ("manifests.bin", "journal-a.bin", "journal-b.bin"):
        if not (out/name).stat().st_size:
            raise ValueError("empty maintenance fixture")
    rows.append("provisioned")
    build = ["cargo", "build", "--locked", "--offline", "--release", "--target", TARGET, FORMAT]
    boot = work/TARGET/"release/fr8026d-boot"
    result = command(*build, "--no-default-features", "--features", "product-ota", "--bin", boot.name)
    unit = cargo_unit(result, boot.name, "bin", boot.parent)
    if set(unit["features"]) != profile_checks.firmware_features("fr26", "boot"):
        raise ValueError("missing product boot feature")
    print("boot", linked(unit, boot, "fr26", "boot"))
    rows.append("boot")
    path = boot.with_name("fr8026d-ble")
    for key in FOUR:
        features = ("fr8026d-maintenance" + (",ble-gatt-dle" if key.endswith("-long") else "")
                    + (",ble-gatt-freertos" if key.startswith("freertos") else ""))
        output = command(*build, "--manifest-path", "../fr8029d-bringup/Cargo.toml",
                         "--features", features, "--bin", path.name)
        digest = image(output, path, features, "fr26", "stig-"+key)
        result = command(env["PYTHON"], "-B", "check_stig.py", str(path))
        if result.splitlines() != [STIG] or sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError("missing STIG replay or changed image")
        print("stig-"+key, digest)
        rows.append("stig-"+key)


def execute(name):
    with tempfile.TemporaryDirectory(prefix="mf-profile-") as tmp:
        lab = Path(tmp).resolve()
        work = lab / "target"
        env = dict(os.environ, CARGO_TARGET_DIR=str(work), CARGO_NET_OFFLINE="true", NO_COLOR="1",
                   FREERTOS_KERNEL_DIR=os.environ.get("FREERTOS_KERNEL_DIR", str(ROOT/"devices/target/fr8029d-freertos/kernel")))
        env.pop("GITHUB_OUTPUT", None)
        env.pop("GITHUB_STEP_SUMMARY", None)
        fr26 = name == "fr26"
        cwd = ROOT / "devices/firmware" / ("fr8026d-bringup" if fr26 else "fr8029d-bringup")
        binary = "fr8026d-ble" if fr26 else "fr8029d-ble-adv"
        elf = work / TARGET / "release" / binary
        build = ["sh", "../fr8029d-bringup/build-radio.sh", "--bin", binary, "--offline"]
        rows = []

        def command(args, **extra):
            return run(cwd, env | extra, args)

        def host(case, args, counts, **extra):
            tests(command(["cargo", "test", "--locked", "--offline", *args], **extra), counts, case)
            rows.append(case)

        def link(key, features, *, pack=False, **extra):
            output = command([*build, "--features", features, "--message-format=json-render-diagnostics"], **extra)
            digest = image(output, elf, features, name, key)
            if pack:
                packed = lab / (key + ".tcl")
                command([sys.executable, "-B", "tools/gatt_notify_memory.py", "pack", str(elf), str(packed)])
                if not packed.is_file() or not packed.stat().st_size:
                    raise ValueError("missing SRAM pack")
            print(name, key, digest)
            rows.append(key)

        if name == "central":
            base = "ble-central-board,ble-gatt-event-driven"
            for packet, count in (("short", 16), ("long", 26)):
                opts = ["--features", base + (",ble-gatt-dle" if packet == "long" else ""), "--test", "board_radio"]
                host(packet+"-tests", opts + (["--", "--test-threads=8"] if packet == "long" else []), (count,))
                output = command(["cargo", "clippy", "--locked", "--offline", *opts, FORMAT, "--", "-D", "warnings"])
                record = artifact(output, Path("board_radio"), opts[1], name, packet+"-lint", "test")
                if not record["profile"]["test"]:
                    raise ValueError("missing host lint")
                rows.append(packet+"-lint")
            for runtime in BOTH:
                features = base + ",ble-gatt-xip" + (",ble-gatt-freertos" if runtime == "freertos" else "")
                # HCI qualification uses the host tests and target lint. The production
                # dual-role link has its own A/B slots and is checked by the OTA groups.
                output = command(["cargo", "clippy", "--locked", "--offline", "--release", "--target", TARGET,
                                  "--bin", binary, "--features", features,
                                  "--message-format=json-render-diagnostics", "--", "-D", "warnings"])
                key = runtime + "-clippy"
                record = artifact(output, elf, features, name, key)
                meta, = map(Path, record["filenames"])
                if (not meta.is_relative_to(elf.parent) or meta.suffix != ".rmeta" or not meta.is_file()
                        or record["profile"]["test"] or record["profile"]["debug_assertions"]):
                    raise ValueError("missing ARM release lint evidence")
                rows.append(key)
        elif fr26:
            model = (Path(env["RUNNER_TEMP"]) / "fr80-model/bin/python"
                     if env.get("GITHUB_ACTIONS") == "true" else Path(sys.executable))
            env.update(PYTHON=str(model), FR26_BLE_EVENT_TIMING="01020304")
            command([str(model), "-B", "-c", "import sys; sys.exit(sys.flags.optimize)"])
            manifest = ["--manifest-path", "../../Cargo.toml"]
            host("heartbeat-tests", ["--lib"], (3,))
            compiled = command(["cargo", "build", "--locked", "--release", "--target", TARGET,
                                *manifest, "-p", "fr8026d-chip", "--all-features", FORMAT])
            cargo_unit(compiled, "fr8026d_chip", "lib", work/TARGET/"release")
            rows.append("chip-link")
            host("ota-tests", ["--features", "ble-gatt-ota", "--lib"], (7,))
            host("chip-tests", [*manifest, "-p", "fr8026d-chip", "-p", "fr802x-common", "--all-features"],
                 (17, 1, 5, 10, 3, 4, 68, 8, 4, 2, 0, 0))
            for package, features in SINGLES.items():
                for feature in features:
                    compiled = command(["cargo", "check", "--locked", "--target", TARGET, *manifest, "-p", package,
                                        "--no-default-features", "--features", feature, FORMAT])
                    cargo_unit(compiled, package.replace("-", "_"), "lib", work/TARGET/"debug")
                    profile_checks.single(map(json.loads, compiled.splitlines()), package, feature)
                    rows.append(package+"/"+feature)
            host("backend-tests", ["--manifest-path", "../fr8029d-bringup/Cargo.toml", "--features",
                  "fr8026d-backend,ble-gatt-probe", "--test", "board_radio"], (8,))
            for runtime in BOTH:
                for packet in ("short", "long"):
                    flags = "fr8026d-radio" + (",ble-gatt-dle" if packet == "long" else "")
                    link(runtime+"-"+packet, flags + (",ble-gatt-freertos" if runtime == "freertos" else ""))
            startup = command(["sh", "check_profiles.sh"])
            rows.extend(re.findall(r"^Cortex-M33 model: (\w+) passed for bare startup and FreeRTOS first-task SVC\.$",
                                   startup, re.M))
            maintenance(cwd, env, lab, work, rows)
        elif name == "secure_gatt":
            credentials = lab / "credentials"
            command(["cargo", "run", "--offline", "--locked", "--manifest-path", "../../Cargo.toml",
                     "-p", "moteframe-wearable-protocol", "--example", "bench_credentials", "--",
                     "provision", str(credentials)])
            env["FR29_WEARABLE_CREDENTIAL"] = str(credentials / "board.bin")
            for runtime in BOTH:
                env["FR29_OTA_IMAGE"] = str(Path(env["RUNNER_TEMP"]) / (runtime+"-next.bin"))
                base = "wearable-secure-probe" + (",ble-gatt-freertos" if runtime == "freertos" else "")
                link(runtime+"-short", base)
                link(runtime+"-long", base+",ble-gatt-dle")
        elif name == "mic1":
            host("scheduler", ["--features", "mic1-acquisition", "--test", "board_radio", "--test", "mic-session"],
                 (8, 2), RUSTFLAGS='--cfg feature="ble-gatt-freertos" --cfg feature="ble-gatt-xip"')
            link("bare", "mic1-config-layout-v1")
            link("freertos", "mic1-config-layout-v1,ble-gatt-freertos")
        elif name in ("touch", "m4"):
            if name == "touch":
                base = "touchkey-feedback,"
                host(name, ["--lib", "--features", "touchkey-feedback", "touch_feedback"], (6,))
                rejected = [
                    ("adv", "ble-adv-probe", "requires the ble-gatt-board firmware entry"),
                    ("ota", "ble-gatt-ota", "require separate firmware images"),
                    ("mic-sram", "ble-gatt-board,mic1-acquisition", "requires FreeRTOS Flash with short BLE packets"),
                    ("mic-flash", "mic1-config-layout-v1", "requires FreeRTOS Flash with short BLE packets"),
                    ("long-sram", "ble-gatt-freertos,ble-gatt-dle", "requires a Flash image")]
            else:
                base = "m4-peripherals,"
                host(name, ["--features", "m4-peripherals,mic1-acquisition"],
                     (18, 5, 6, 9, 15, 0, 3, 10, 4, 2, 0, 0, 0, 0, 5, 0, 3, 12, 1, 0, 0))
                rejected = [("long-sram", "ble-gatt-board,ble-gatt-dle",
                             "m4-peripherals with long BLE packets requires a Flash image")]
            link("bare-sram", base+"ble-gatt-board,ble-gatt-mac-probe", pack=True)
            link("freertos-sram", base+"ble-gatt-freertos,ble-gatt-mac-probe", pack=True)
            link("bare-flash", base+"ble-gatt-xip-compact")
            link("freertos-flash", base+"ble-gatt-xip-compact,ble-gatt-freertos")
            for key, features, diagnostic in rejected:
                run(cwd, env, [*build, "--features", base+features], reject=diagnostic)
                rows.append(key)
        return rows
