"""Check reviewed Cargo boundaries, external API consumers and CI execution evidence."""
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

if __package__:
    from . import ci_details, device_evidence, device_profiles
else:
    import ci_details, device_evidence, device_profiles

ROOT = Path(__file__).resolve().parents[1]
PORTABLE = {"moteframe-" + name for name in ("assets", "ble", "core", "display", "i2c", "input", "storage", "ui")}
LIMITS = "Offline checks only. Hardware and production SDK qualification require separate evidence."
RANK = {"crates": 0, "chips": 1, "boards": 2}
RUNTIMES = ROOT / "devices/runtimes"
BUILD_HELPER = "moteframe-firmware-build"
TASK_RUNTIME = "moteframe-runtime-freertos"
UART_RUNTIME = "mh1902t-uart-irq"
UARTS = ("uart1", "uart2")
RUNTIME_LIBS = {"mh1902t-rt": RUNTIMES / "mh1902t-rt", BUILD_HELPER: RUNTIMES / "freertos",
                TASK_RUNTIME: RUNTIMES / "freertos-runtime", UART_RUNTIME: RUNTIMES / UART_RUNTIME}
MH_FIRMWARE = ROOT / "devices/firmware/mh1902t-bringup"


MEMBERS = {
    "fr8029d-evb": "boards/fr8029d-evb",
    "fr802x-common": "chips/freqchip/fr802x/common",
    "mh1902t-chip": "chips/megahunt/mh1902t",
    **{n+"-chip": "chips/freqchip/fr802x/"+n for n in ("fr8026d", "fr8029d", "fr8029dp")},
    **{n: "crates/"+n for n in ("ble-controller", "ble-host-trouble", "moteframe-services",
                               "moteframe-bd1866", "moteframe-gh3026", "moteframe-sgm41562",
                               "moteframe-sc7a20", "moteframe-gx112", "moteframe-ota",
                               "moteframe-wearable-protocol")},
}


def membership(actual):
    if actual != MEMBERS:
        raise ValueError("review device workspace names and paths")


def runtime(value):
    key = re.sub(r"[-_.+]", "", value.lower())
    return any(name in key for name in ("freertos", "mh1902trt", "moteframefirmwarebuild", "mh1902tuartirq"))


def target_tree(text, expected=None):
    """Read Cargo's depth-prefixed selected edges, preserving the offending path."""
    path, found = [], set()
    for line in text.splitlines():
        if not line or line == "[build-dependencies]":
            continue
        match = re.fullmatch(r"([0-9]+)([^ ]+) v.+\|([^ ]*)(?: \(\*\))?", line)
        if not match or int(match[1]) > len(path):
            raise ValueError("unrecognized target graph")
        name = match[2]
        path[int(match[1]):] = [name]
        flags = set(match[3].split(",")) if match[3] else set()
        if runtime(name) or any(map(runtime, flags)):
            raise ValueError("runtime dependency via " + " -> ".join(path))
        if expected is not None and name in PORTABLE | MEMBERS.keys() and name not in expected:
            raise ValueError("unexpected framework path " + " -> ".join(path))
        if expected is not None and name in expected:
            if flags != expected[name]:
                raise ValueError("unexpected target features via " + " -> ".join(path))
            found.add(name)
    if not path or (expected is not None and found != expected.keys()):
        raise ValueError("incomplete target graph")


def device_features(selection):
    if selection == ("--all-features",):
        return None
    expected = {name: set() for name in MEMBERS}
    expected["moteframe-i2c"] = {"controller"}
    expected["fr802x-common"] = {"radio-records"}
    if not selection:
        expected.update({
            "ble-host-trouble": {"compact-peripheral", "default", "peripheral"},
            "fr8026d-chip": {"default", "factory-trim", "fr802x-common", "jedec"},
            "fr8029d-chip": {"default", "factory-trim", "gpio", "pwm", "saradc", "timer0", "touchkey"},
            "fr8029d-evb": {"default", "gpio", "mic1", "touchkey"},
            "fr8029dp-chip": {"default"}, "mh1902t-chip": {"default"}, "moteframe-services": {"default"},
        })
        expected["fr802x-common"].update({"factory-trim", "gpio", "pmu", "pwm", "saradc", "timer0", "touchkey"})
    return expected


def root_features(root, selection):
    merged = device_features(selection)
    expected = {root: merged[root]}
    if root == "fr8026d-chip" and not selection:
        expected["fr802x-common"] = {"factory-trim"}
    if root == "fr8029d-chip":
        expected["fr802x-common"] = merged["fr802x-common"]
    if root == "fr8029d-evb":
        expected["fr8029d-chip"] = set() if selection else {"gpio", "saradc", "touchkey"}
        expected["fr802x-common"] = {"radio-records"}
        if not selection:
            expected["fr802x-common"].update({"gpio", "pmu", "saradc", "touchkey"})
    if root == "fr802x-common":
        expected[root] = set()
    return expected


def uart_tree(text, ports):
    """Resolve the IRQ provider on its own so firmware feature unification cannot mask a missing edge."""
    flags = ",".join(ports)
    expected = [f"0{UART_RUNTIME} v0.1.0 ({RUNTIME_LIBS[UART_RUNTIME]})|{flags}"]
    if ports:
        expected.append(f"1mh1902t-chip v0.1.0 ({ROOT}/devices/{MEMBERS['mh1902t-chip']})|{flags}")
    if text.splitlines() != expected:
        raise ValueError("unexpected standalone UART IRQ dependencies")


def mh_tree(text, rtos, kind, ports=()):
    """Keep host and target edges separate, including both paths to the same chip."""
    flags = "default," + ("freertos," if rtos else "") + "sdk-reference"
    suffix = "," + ",".join(ports) if ports else ""
    expected = [f"0mh1902t-bringup v0.1.0 ({MH_FIRMWARE})|{flags}{suffix}"]
    chip = f"mh1902t-chip v0.1.0 ({ROOT}/devices/{MEMBERS['mh1902t-chip']})|default{suffix}"
    if kind == "normal":
        expected.append("1" + chip)
    expected.append(f"1mh1902t-rt v0.1.0 ({RUNTIME_LIBS['mh1902t-rt']})|")
    if kind == "normal" and ports:
        expected.extend([f"1{UART_RUNTIME} v0.1.0 ({RUNTIME_LIBS[UART_RUNTIME]})|{','.join(ports)}", "2" + chip])
    if rtos:
        provider = {"normal": TASK_RUNTIME, "build": BUILD_HELPER}[kind]
        expected.append(f"1{provider} v0.1.0 ({RUNTIME_LIBS[provider]})|")
    if text.splitlines() != expected:
        raise ValueError(f"unexpected MH1902T {kind} dependencies")


def resolved_trees():
    runtime_args = ("--manifest-path", "devices/runtimes/Cargo.toml", "-e", "normal,build")
    output = ("--prefix", "depth", "--format", "{p}|{f}")
    helper = cargo("tree", "-p", BUILD_HELPER, *runtime_args, *output)
    if helper.splitlines() != [f"0{BUILD_HELPER} v0.1.0 ({RUNTIME_LIBS[BUILD_HELPER]})|"]:
        raise ValueError("unexpected host build helper graph")
    target_args = ("--target", "thumbv7m-none-eabi", "--no-dedupe", *output)
    for ports in ((), ("uart1",), ("uart2",), UARTS):
        selected = ("--features", ",".join(ports)) if ports else ()
        uart_tree(cargo("tree", "-p", UART_RUNTIME, *runtime_args, *target_args, *selected), ports)
        for rtos in (False, True):
            flags = ",".join(("sdk-reference", *ports)) + (",freertos" if rtos else "")
            for kind in ("normal", "build"):
                mh_tree(cargo("tree", "--manifest-path", str(MH_FIRMWARE / "Cargo.toml"), "-e", kind,
                              "--features", flags, *target_args), rtos, kind, ports)
    for target in ("thumbv8m.main-none-eabi", "thumbv7m-none-eabi"):
        args = ("tree", "--workspace", "--target", target, *output)
        for selection in ((), ("--no-default-features",), ("--all-features",)):
            target_tree(cargo(*args, "--manifest-path", "devices/Cargo.toml", "-e", "normal,build", *selection),
                        device_features(selection))
            for name in ("mh1902t-rt", TASK_RUNTIME):
                library = cargo("tree", "-p", name, *args[2:], *runtime_args, *selection)
                if library.splitlines() != [f"0{name} v0.1.0 ({RUNTIME_LIBS[name]})|"]:
                    raise ValueError("unexpected target graph for " + name)
        for selection in ((), ("--no-default-features",)):
            for root, path in MEMBERS.items():
                if path.startswith(("boards/", "chips/")):
                    target_tree(cargo("tree", "-p", root, *args[2:], "--manifest-path", "devices/Cargo.toml",
                                      "-e", "normal,build", *selection), root_features(root, selection))
            expected = {n: set() for n in PORTABLE}
            if not selection:
                expected["moteframe-ui"] = {"default", "layout", "refresh", "damage"}
            target_tree(cargo(*args, "-e", "normal", *selection), expected)


def layers(graph):
    # A non-increasing rank on every edge also constrains every transitive path.
    for source, targets in graph.items():
        rank = RANK.get(source.split("/")[0])
        if rank is None:
            raise ValueError("unknown device layer")
        for target in targets:
            if target not in graph or RANK.get(target.split("/")[0], 3) > rank:
                raise ValueError(f"invalid layer dependency {source} -> {target}")


def defaults(packages):
    expected = {name: [] for name in PORTABLE}
    expected["moteframe-ui"] = ["damage", "layout", "refresh"]
    if {p["name"]: sorted(p["features"].get("default", [])) for p in packages} != expected:
        raise ValueError("portable default features or members changed")


def device_graph(packages):
    paths = {Path(p["manifest_path"]).resolve().parent.relative_to(ROOT / "devices").as_posix():
             p["name"] for p in packages}
    graph = {k: [] for k in paths}
    for pkg in packages:
        src = Path(pkg["manifest_path"]).resolve().parent.relative_to(ROOT / "devices").as_posix()
        features = pkg["features"]
        declared = set(features).union(*features.values())
        if any(map(runtime, declared)):
            raise ValueError("runtime selection belongs in firmware")
        for dep in pkg["dependencies"]:
            if dep["kind"] == "dev":
                continue
            name = dep["name"]
            if runtime(name) or runtime(dep.get("rename") or "") or any(map(runtime, dep["features"])):
                raise ValueError(f"runtime dependency via {src} -> {name}")
            if "path" not in dep:
                if name in paths.values() or name in PORTABLE:
                    raise ValueError("foreign framework dependency")
                continue
            path = Path(dep["path"]).resolve()
            if name in PORTABLE and path == ROOT / "crates" / name:
                continue
            dest = path.relative_to(ROOT / "devices").as_posix()
            if paths.get(dest) != name:
                raise ValueError("unknown device provider")
            graph[src].append(dest)
    layers(graph)
    if not graph:
        raise ValueError("empty device workspace")
    return len(graph)


def runtime_consumers(metadata):
    """Walk all workspace roots and their normal/build edges, including conditional helpers."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    roots = set(metadata["workspace_members"])
    todo = list(roots)
    seen = set()
    while todo:
        key = todo.pop()
        if key in seen:
            continue
        seen.add(key)
        for edge in nodes[key]["deps"]:
            if not any(k["kind"] in (None, "build") for k in edge["dep_kinds"]):
                continue
            dep = packages[edge["pkg"]]
            if key not in roots and (runtime(dep["name"]) or runtime(edge["name"])):
                raise ValueError("indirect runtime dependency via " + packages[key]["name"])
            todo.append(edge["pkg"])
    return [packages[key] for key in metadata["workspace_members"]]


def runtime_dependency(dep, directory, optional):
    """Check the source, version and flags on a direct runtime edge."""
    return (dep.get("path") and Path(dep["path"]).resolve() == directory and dep.get("source") is None
            and dep["req"] == "=0.1.0" and not dep["uses_default_features"] and not dep["features"]
            and dep["rename"] is None and dep["target"] is None and dep["optional"] == optional)


def runtime_contracts(packages, consumers):
    """Check every runtime provider and its direct, explicitly selected firmware edges."""
    if len(packages) != len(RUNTIME_LIBS) or {p["name"] for p in packages} != RUNTIME_LIBS.keys():
        raise ValueError("review runtime workspace membership")
    for package in packages:
        directory = RUNTIME_LIBS[package["name"]]
        features = {}
        deps = package["dependencies"]
        if package["name"] == UART_RUNTIME:
            features = {port: ["dep:mh1902t-chip", "mh1902t-chip/" + port] for port in UARTS}
            if (len(deps) != 1 or deps[0]["name"] != "mh1902t-chip" or deps[0]["kind"] is not None
                    or not runtime_dependency(deps[0], ROOT / "devices" / MEMBERS["mh1902t-chip"], True)):
                raise ValueError("expected only an optional chip dependency for the UART IRQ provider")
        elif deps:
            raise ValueError("unexpected dependency for " + package["name"])
        if (package["version"] != "0.1.0" or Path(package["manifest_path"]).resolve() != directory / "Cargo.toml"
                or package["features"] != features
                or [t["kind"] for t in package["targets"]] != [["lib"]]
                or Path(package["targets"][0]["src_path"]).resolve() != directory / "src/lib.rs"):
            raise ValueError("expected a standalone library for " + package["name"])
    owners = {"mh1902t-bringup": MH_FIRMWARE, "external-mh1902t": ROOT / "examples/external-mh1902t"}
    expected = {(owner, "mh1902t-rt", kind) for owner in owners for kind in (None, "build")}
    expected.add(("mh1902t-bringup", BUILD_HELPER, "build"))
    expected.add(("mh1902t-bringup", TASK_RUNTIME, None))
    expected.add(("mh1902t-bringup", UART_RUNTIME, None))
    selections = {
        "freertos": ["dep:" + BUILD_HELPER, "dep:" + TASK_RUNTIME],
        **{port: ["mh1902t-chip/" + port, "dep:" + UART_RUNTIME, UART_RUNTIME + "/" + port] for port in UARTS},
        "uart1-rx-hex": ["uart1"], "uart1-rx-diag": ["uart1-rx-hex"],
    }
    for fw in consumers:
        owner = fw["name"]
        if owner == "mh1902t-bringup":
            features = fw["features"]
            if (any(features.get(key) != flags for key, flags in selections.items())
                    or any(runtime(flag) or flag in selections or flag.startswith("mh1902t-chip/uart")
                           for key, flags in features.items() if key not in selections for flag in flags)):
                raise ValueError("unexpected MH1902T runtime selection")
        for dep in fw["dependencies"]:
            name = dep["name"]
            path = Path(dep["path"]).resolve() if dep.get("path") else None
            if not (runtime(name) or runtime(dep.get("rename") or "") or path and path.is_relative_to(RUNTIMES)):
                continue
            edge = (owner, name, dep["kind"])
            optional = name in (BUILD_HELPER, TASK_RUNTIME, UART_RUNTIME) or owner == "external-mh1902t"
            if (edge not in expected or Path(fw["manifest_path"]).resolve() != owners[owner] / "Cargo.toml"
                    or not runtime_dependency(dep, RUNTIME_LIBS[name], optional)):
                raise ValueError("unexpected runtime edge from " + owner)
            expected.remove(edge)
    if expected:
        raise ValueError("missing runtime or host build dependency")


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--offline", "--locked"], cwd=ROOT,
                                   text=True, timeout=180)


def contracts():
    if __package__:
        from .delivery import verify_policies
    else:
        from delivery import verify_policies
    verify_policies((path, path.read_text()) for path in (ROOT / "docs/standards").glob("*.md"))
    meta = ("metadata", "--format-version", "1", "--no-deps", "--all-features")
    defaults(json.loads(cargo(*meta))["packages"])
    packages = json.loads(cargo(*meta, "--manifest-path", "devices/Cargo.toml"))["packages"]
    count = device_graph(packages)
    runtimes = json.loads(cargo(*meta, "--manifest-path", "devices/runtimes/Cargo.toml"))["packages"]
    entry_packages = []
    # No platform filter: disabled target conditions must not hide a runtime edge.
    for manifest in sorted([*ROOT.glob("devices/firmware/*/Cargo.toml"), *ROOT.glob("examples/*/Cargo.toml")]):
        raw = cargo("metadata", "--format-version", "1", "--all-features", "--manifest-path", str(manifest))
        entry_packages.extend(runtime_consumers(json.loads(raw)))
    runtime_contracts(runtimes, entry_packages)
    membership({p["name"]: Path(p["manifest_path"]).resolve().parent.relative_to(ROOT/"devices").as_posix()
                for p in packages})
    resolved_trees()
    if count != len(MEMBERS) or count != len(packages):
        raise ValueError("review device workspace membership")
    consumers()
    print(f"Checked {count} device members and {len(PORTABLE)} portable crates in debug and release")


def consumers():
    for profile in ("debug", "release"):
        if run_consumer(profile) != f"{profile} consumer passed\n":
            raise ValueError(f"incomplete {profile} consumer checks")


def run_consumer(profile):
    if __package__:
        from .cargo_artifacts import library_flags, target_libraries
    else:
        from cargo_artifacts import library_flags, target_libraries
    release = profile == "release"
    artifacts = cargo("build", "--lib", "--workspace", "--message-format=json",
                      *(["--release"] if release else []))
    libs = target_libraries(artifacts, profile)
    flags = library_flags(libs)
    expected = {name.replace("-", "_") for name in PORTABLE}
    seen = set()
    for line in artifacts.splitlines():
        record = json.loads(line)
        if record.get("reason") != "compiler-artifact":
            continue
        name = record["target"]["name"]
        if name not in expected:
            continue
        settings = record["profile"]
        if (name in seen or libs.get(name) not in record["filenames"]
                or settings["test"] or settings["debug_assertions"] != (not release)
                or settings["opt_level"] != ("s" if release else "0")):
            raise ValueError(f"unexpected {profile} library configuration for {name}")
        seen.add(name)
    if seen != expected:
        raise ValueError("missing portable API")
    with tempfile.TemporaryDirectory(prefix="mf-api-") as directory:
        exe = Path(directory) / "consumer"
        options = ["-Copt-level=s", "-Cpanic=abort", "-Cdebug-assertions=no", "-Clto", "-Ccodegen-units=1"] if release else []
        subprocess.run(["rustc", "--edition=2024", "-Dwarnings", *options, "scripts/probes/consumer.rs",
                        *flags, "-o", exe], cwd=ROOT, check=True, timeout=90)
        return subprocess.check_output([exe], text=True, timeout=10)


# Ordered, independent expectations. Each key names a step and the receipts it must emit.
DEVICE_GROUPS = {
    "admission": ("devices", (
        "cargo test --locked --offline -p moteframe-ota --all-features",
        "cargo clippy --locked --offline -p moteframe-ota --all-features --all-targets -- -D warnings",
        "cargo clippy --locked --offline --manifest-path firmware/fr8029d-bringup/Cargo.toml --features ota-release-auth --lib --target thumbv8m.main-none-eabi -- -D warnings",
        "cargo test --locked --offline --manifest-path firmware/fr8029d-bringup/Cargo.toml --features ota-release-auth --test ota_ab",
    )),
    "roles": ("devices", (
        "cargo test --locked --offline -p ble-host-trouble --no-default-features --features compact-peripheral",
        "cargo test --locked --offline -p ble-controller -p ble-host-trouble --no-default-features --features ble-host-trouble/central",
        "cargo check --locked --offline -p ble-host-trouble --no-default-features --features central --target thumbv8m.main-none-eabi",
        "cargo test --locked --offline -p ble-controller -p ble-host-trouble --no-default-features --features ble-host-trouble/dual-role",
        "cargo check --locked --offline -p ble-host-trouble --no-default-features --features dual-role --target thumbv8m.main-none-eabi",
    )),
    "handoff": ("devices/firmware/fr8029d-bringup", (
        "cargo test --locked --offline --features ble-ota-role-switch,qspi-config --test ota_roles --test ota_ab --test mic-session",
        "cargo check --locked --offline --features ble-ota-role-switch --lib --target thumbv8m.main-none-eabi",
        "cargo test --locked --offline --features ble-dual-role-runner --lib --test dual_runner",
        "cargo test --locked --offline --features ble-dual-role-runner,ota-release-auth --test dual_runner",
        "cargo test --locked --offline --features ble-dual-role-runner,ota-release-auth,ble-gatt-dle --test dual_runner",
        "cargo test --locked --offline --features ble-dual-role-runner,ota-admission-trace --lib --test dual_runner",
        "cargo test --locked --offline --features ble-ab-maintenance,ble-gatt-probe,ota-release-auth --lib --test ota_ab",
        "cargo test --locked --offline --features ble-ab-maintenance,ble-gatt-dle,ota-release-auth --lib --test board_radio -- --test-threads=8",
        "cargo clippy --locked --offline --features ble-ab-maintenance,ble-gatt-probe,ota-release-auth --lib --test ota_ab -- -D warnings",
        "cargo clippy --locked --offline --features ble-dual-role-runner --lib --test dual_runner -- -D warnings",
        "cargo clippy --locked --offline --features ble-dual-role-runner --lib --target thumbv8m.main-none-eabi -- -D warnings",
    )),
    "mh1902t": (".", (
        "cargo fmt --manifest-path devices/Cargo.toml -p mh1902t-chip -- --check",
        "cargo fmt --manifest-path devices/firmware/mh1902t-bringup/Cargo.toml -- --check",
        "cargo test --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip",
        "cargo test --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip --all-features",
        "cargo clippy --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip --all-features --all-targets -- -D warnings",
        "cargo clippy --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip --all-features --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip --all-targets -- -D warnings",
        "cargo clippy --manifest-path devices/Cargo.toml --frozen -p mh1902t-chip --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen -p moteframe-runtime-freertos --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --features uart1 --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --features uart2 --target thumbv7m-none-eabi -- -D warnings",
        "cargo clippy --manifest-path devices/runtimes/Cargo.toml --frozen -p mh1902t-uart-irq --all-features --target thumbv7m-none-eabi -- -D warnings",
        "python3 -B -m scripts.runtime_probe",
        "python3 -B -m scripts.uart_probe",
        "python3 -B devices/firmware/mh1902t-bringup/check.py",
        "python3 -B devices/firmware/mh1902t-bringup/check_faults.py -v",
    )),
    "recovery": ("devices/firmware/fr8029d-bringup/tools", (
        "tclsh ../../../../scripts/probes/flash-evidence.tcl",
        "python3 -m unittest discover -v",
    )),
}


def run_device_command(command, directory, env, check):
    if check is None and not command.startswith(("cargo clippy ", "cargo check ", "cargo fmt ")):
        raise ValueError("missing outcome check")
    # unittest writes results to stderr. Keep unrelated diagnostics on the
    # original stream, and always replay the captured stream on failures.
    channel = "stderr" if check and check[0] is device_evidence.python_suite else "stdout"
    capture = {channel: subprocess.PIPE} if check else {}
    args = command.split()
    if args[0] == "python3":
        args[0] = sys.executable
    try:
        result = subprocess.run(args, cwd=ROOT / directory, check=True, env=env,
                                text=True, **capture)
    except subprocess.CalledProcessError as exc:
        print(getattr(exc, channel) or "", end="", file=getattr(sys, channel))
        raise
    if check:
        output = getattr(result, channel)
        print(output, end="", file=getattr(sys, channel))
        verify, *args = check
        verify(output, *args)
        return output


def device_environment(name, command):
    env = os.environ.copy()
    env["NO_COLOR"] = "1"
    env.pop("GITHUB_OUTPUT", None)
    env.pop("MF_RESET_SEED", None)
    if name == "mh1902t":
        env.setdefault("FREERTOS_KERNEL_DIR", str(ROOT / "devices/target/fr8029d-freertos/kernel"))
    if name == "handoff" and "ble-dual-role-runner,ota-release-auth,ble-gatt-dle" in command:
        env["TROUBLE_HOST_L2CAP_RX_QUEUE_SIZE"] = "8"
    return env


def device_group(name):
    """Run only the checked-in argument lists, without a shell or hardware runners."""
    directory, commands = DEVICE_GROUPS[name]
    if not commands:
        raise ValueError("empty device group")
    for command, check in zip(commands, device_evidence.CHECKS[name], strict=True):
        env = device_environment(name, command)
        print(command, flush=True)
        run_device_command(command, directory, env, check)
    receipt("checked")


def reset_trace(output, seed):
    """Require one complete, unambiguous trace in addition to the Rust assertions."""
    lines = [line for line in output.splitlines()
             if line.startswith("MF_RESET_SEED=") or " -> " in line]
    expected = [f"MF_RESET_SEED={seed}"]

    # Independently replay the fixture's u32 generator. A plausible prefix
    # from another run must never stand in for the requested seed.
    def draw(limit):
        nonlocal seed
        seed = (seed * 1_664_525 + 1_013_904_223) & 0xffffffff
        return (seed >> 8) % limit

    for direction in ("A -> B", "B -> A"):
        size = 8192 + draw(2048)
        expected.append(f"{direction} download offset={4096 + draw(size - 4096)}")
        for stage in ("Publish", "Attempt", "Confirm"):
            cuts = (draw(4096), draw(88), draw(8), 8)
            for op, prefix in zip((0, 1, 2, 2), cuts, strict=True):
                expected.append(f"{direction} {stage} operation={op} persisted={prefix}")
    if lines != expected:
        raise ValueError("missing, reordered or mismatched seeded reset points")


def fault_replay(seed, rounds, threads):
    """Host-only reproducer. Reuse the exact handoff inventories without issuing CI receipts."""
    if not 0 <= seed < 2**32 or not 1 <= rounds <= 32 or threads not in (1, 8):
        raise ValueError("expected u32 seed, 1..32 rounds and 1 or 8 threads")
    directory, commands = DEVICE_GROUPS["handoff"]
    inventory = tuple(zip(commands, device_evidence.CHECKS["handoff"], strict=True))

    def run(features, current=None):
        prefix = f"cargo test --locked --offline --features {features} "
        (command, check), = [(cmd, case) for cmd, case in inventory if cmd.startswith(prefix)]
        env = device_environment("handoff", command)
        if current is not None:
            env["MF_RESET_SEED"] = str(current)
        command += f" -- --test-threads={threads} --show-output"
        print(command, flush=True)
        return run_device_command(command, directory, env, check)

    for i in range(rounds):
        current = (seed + i) % 2**32
        print(f"reset round={i+1} seed={current}", flush=True)
        reset_trace(run("ble-ota-role-switch,qspi-config", current), current)
    run("ble-dual-role-runner")
    run("ble-dual-role-runner,ota-release-auth,ble-gatt-dle")
    print(f"PASS host replay: {rounds * 26} reset points, MIC/config handoff, short and DLE pool recovery")


def replay_cli(argv):
    import argparse
    parser = argparse.ArgumentParser(description=fault_replay.__doc__)
    parser.add_argument("--seed", type=lambda s: int(s, 0), default=0x8029d001)
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--threads", type=int, choices=(1, 8), default=8)
    args = parser.parse_args(argv)
    try:
        fault_replay(args.seed, args.rounds, args.threads)
    except ValueError as exc:
        parser.error(str(exc))


def profile(name):
    if not __debug__ or os.environ.get("PYTHONOPTIMIZE"):
        raise ValueError("profile checks require Python assertions")
    rows = device_profiles.execute(name)
    device_profiles.verify(name, rows)
    print(name, "verified", *rows)
    receipt("checked")


SWIFT_PASS = {
    "connect": "BLE probe advertisement, exchange, FR8029DP sequence and clock checks passed",
    "compat": "SDK probe target and advertisement checks passed",
    "ota": "BLE OTA client tests passed",
    "faults": "BLE OTA fault injection tests passed",
    "peripheral": "BLE peripheral echo, backpressure, split notifications and subscription isolation passed\n"
                  "Central qualification requires full, sequential reconnect rounds from the same peer",
    "secure": "PASS App framing and OTA manifest",
    "finish": "PASS FINISH replay evidence and single authenticated retry write",
    "fr26": "PASS FR26 pre-auth RESUME denial, sector resume, bounded FINISH batches, persistent recovery and activation",
}


def swift_result(key, output):
    if output.splitlines() != SWIFT_PASS[key].splitlines():
        raise ValueError(f"{key}: missing, extra or mismatched self-test output")
    print(SWIFT_PASS[key])
    receipt("tested")


def swift_test(key, command):
    # Wait for the process to exit successfully before accepting even a perfect marker.
    return (f"output=$({command}) && printf '%s\\n' \"$output\" | "
            f"python3 -B scripts/assurance.py swift {key}"), ("tested",)


# Multi-command device steps retain their reviewed directory, shell, loops and
# final success marker. Pin the complete block independently of the guide lock.
DEVICE_STEPS = {
    "portable_arm": "2fcee70aff0bec45f5f3651b1c28d152a9ffb7f7e155105d4bb00d0abc72f638",
    "i2c_drivers": "c71c40e09515be65875ebd93a49e765d6b0d12e97637ebbea5500b21badcb770",
    "controller": "eaa7c66cce7ad0ef5a09bba71a461254c4827093efbd660ab88ddb5c5750a7b2",
    "scan": "21a38b6c3453614f1df6e8016e3ed0cb475a8b8abf8073a8b02c4d8f80168579",
    "initiator": "10323467ca047e485ac9ed8174c24f27e0c8cdb4ac0f64205a953aeb49ba44e1",
    "central_probe": "342d4803b58cbafd223911a2dfc6194914fd2b34bed5bf64464a45aae3502a46",
    "dp_io": "83ebc749160ac23d086daf0456235a85fefa2b13728849914859dc78fc3f29bf",
    "bare_host": "346e359b2cd769add70899fe2c937d42830186b04694a42070109bc1b069f5a4",
    "gatt_dle": "99d394ac89642b26ce8fef045c1b1ce48cc0731ef9af641f1bb5b5dddf5c96eb",
    "rtos": "cb479c82c5eef8be94428caf44321d26a73ecac01f540fb731d1a4c2887ac9c6",
    "i2c_probe": "342e3d982abee895c615bd95c87b19a83048c5943e8dcf1086f31922deed8db7",
    "receivers": "4d9de52fbe670499927b6fbbfd77a060691df44349e1d86a13312c8a0e4226a4",
    "vectors": "6b1cdb617fb6011988a19051fef3ccc7a920a015d4deb6b4ad4ad06f6a5e3f47",
}


PREPARATIONS = {
    "setup": "f159fd2c66cce38aeb8c3e4675da095fe3b9afab1cf6fae9fe88932471463c8c",
    "py314": "535dc4a44a223b10a6813332db3a976b8f443db43d6cc0d89d0b394128d7106b",
    "py311": "b38d30403720d5a66dfc7f8ae6fada620406cd8163b5d38c384e25f113ca6312",
    "checkout": "3e7913fe8460cca12c6efcf818783ed058f7b37b2e14591d75c2bd33cd57f1b0",
    "rust_tools": "0290fa4bfb34fd1ea28fe826793baede6f42e109d87b700364d5c745e0ff7434",
    "offline_fetch": "ee6a6ba9bec2e805578aab908eb917b93c36086a2770ad3ecb5caa64847a2ad1",
    "gitleaks_setup": "dcaa37b75f7e5dbc7c8f6058cc866787a7e5362bd89aa14f22055b3b109ea4e8",
    "policy_setup": "32bdedf51a3df417d6d292833d53f9cc76e758c754097cb15ba1558eb0ffbbb0",
    "device_fetch": "2b9e1457745740451f4cd9180d08c24d05c037884869609f581d2fd553769193",
    "riscv_setup": "58ea9d9219d6f414d7914b5b8dbb71c36b1ae286e0a8d967d44210c1100ec408",
    "kernel_setup": "e6f5fba042b3cec89eb0498c19e862a2b08e6d08ee8427412aa8f466b01e1d12",
    "qemu_setup": "29e8cd5d257d79677c70495147e0c744ec748829cf795a513b113a0a5c5c2f78",
    "model_setup": "f58dd8e67853a3b99ed81d23832fb33ed2d78033503568d34490eb7ef7e5b6b3",
}


JOBS = {
    "offline-regression": {
        "checkout": ("Prepare source checkout", ()),
        "py311": ("Prepare Python 3.11", ()),
        "rust_tools": ("Prepare pinned Rust toolchain", ()),
        "offline_fetch": ("Fetch locked dependencies before offline verification", ()),
        "gitleaks_setup": ("Install Gitleaks for the worktree scan regression", ()),
        "secrets": ("make secrets", ()),
        "portable": ("make skills check build sdk-switch", ("contracts", "native", "python")),
        "sanitize": ("make sdk-sanitize power-replay", ("sanitize", "joint")),
        "setup": ("Prepare isolated Miri runtime", ()),
        "miri": ("make callback-miri", ("miri",)),
        "policy_setup": ("Prepare pinned policy tools and advisory data", ()),
        "policy": ("make supply-chain", ("audit",)),
    },
    "device-regression": {
        "checkout": ("Prepare source checkout", ()),
        "rust_tools": ("Prepare pinned Rust toolchain", ()),
        "device_fetch": ("Fetch locked guide and device dependencies before offline builds", ()),
        "riscv_setup": ("Prepare RISC-V compiler target", ()),
        "portable_arm": ("Cross-compile the shared protocol and OTA engine", ("checked",)),
        "i2c_drivers": ("Check shared I2C peripheral drivers on host and Cortex-M33", ("checked",)),
        "controller": ("Lint the shared BLE controller", ("checked",)),
        "admission": ("python3 -B scripts/assurance.py device admission", ("checked",)),
        "roles": ("python3 -B scripts/assurance.py device roles", ("checked",)),
        "handoff": ("python3 -B scripts/assurance.py device handoff", ("checked",)),
        "scan": ("Check FR8029D passive scan SRAM probe", ("checked",)),
        "initiator": ("Check FR802x legacy initiator records", ("checked",)),
        "central_probe": ("Build FR8029D Central SRAM probe", ("checked",)),
        "dp_io": ("Check FR8029DP PSRAM, SPI, I2C0 and startup power", ("checked",)),
        "bare_host": ("Check FR8029D host and bare-metal build", ("checked",)),
        "gatt_dle": ("Check optional data length and the SDK GATT profile", ("checked",)),
        "kernel_setup": ("Prepare FreeRTOS kernel checkout", ()),
        "rtos": ("Check FR8029D FreeRTOS build", ("checked",)),
        "qemu_setup": ("Prepare offline MH1902T emulator", ()),
        "mh1902t": ("python3 -B scripts/assurance.py device mh1902t", ("checked",)),
        "central": ("python3 -B scripts/assurance.py profile central", ("checked",)),
        "model_setup": ("Prepare Cortex-M33 model tools", ()),
        "signed": ("scripts/profile_budget.py signed ", ("signed", "ota_signed")),
        "summaries": ("make peripheral-summary ", ("product", "mh", "services")),
        "psram": ("scripts/profile_budget.py dp ", ("dp", "ota_dp")),
        "stack": ('cargo build --locked --offline --profile gatt --target thumbv8m.main-none-eabi --bin fr8029dp-heartbeat --features freertos,psram,ble-gatt-client,ble-service-timing', ("gatt_stack",)),
        "fr26": ("python3 -B scripts/assurance.py profile fr26", ("checked",)),
        "i2c_probe": ("Build FR8029D I2C0 probe for both runtimes", ("checked",)),
        "mic1": ("python3 -B scripts/assurance.py profile mic1", ("checked",)),
        "receivers": ("Test OTA and build both receivers with a matching target image", ("checked",)),
        "secure_gatt": ("python3 -B scripts/assurance.py profile secure_gatt", ("checked",)),
        "digest": ("scripts/profile_budget.py digest ", ("digest", "ota_digest", "ota_manifest")),
        "vectors": ("Validate event-driven SRAM images and interrupt vectors", ("checked",)),
        "touch": ("python3 -B scripts/assurance.py profile touch", ("checked",)),
        "m4": ("python3 -B scripts/assurance.py profile m4", ("checked",)),
        "recovery": ("python3 -B scripts/assurance.py device recovery", ("checked",)),
        "py314": ("Prepare Python 3.14", ()),
        "python_tests": ("python3 -B -m scripts.python_cases reviewed", ("python",)),
        "guides": ("make guide-tests", ("guides",)),
    },
    "mac-probe-regression": {
        "checkout": ("Prepare source checkout", ()),
        "connect": swift_test("connect", 'swift -D BLE_CONNECT_TESTS devices/scripts/ble_connect.swift'),
        "compat": swift_test("compat", 'swift -D BLE_SDK_COMPAT_TESTS devices/scripts/ble_sdk_compat.swift'),
        "ota": swift_test("ota", 'swift -D BLE_OTA_TESTS devices/scripts/ble_ota.swift'),
        "faults": swift_test("faults", 'swift -D BLE_OTA_TESTS -D BLE_OTA_FAULTS devices/scripts/ble_ota.swift'),
        "peripheral": swift_test("peripheral", 'swift -D BLE_PERIPHERAL_TESTS devices/scripts/ble_peripheral.swift'),
        "type_peripheral": ('swiftc -warnings-as-errors -typecheck devices/scripts/ble_peripheral.swift', ()),
        "type_ota": ('swiftc -typecheck devices/scripts/ble_ota.swift', ()),
        "secure_build": ('swiftc -warnings-as-errors devices/scripts/ble_wearable_secure.swift -o "$RUNNER_TEMP/ble_wearable_secure"', ()),
        "secure": swift_test("secure", 'exec "$RUNNER_TEMP/ble_wearable_secure" --self-test'),
        "finish": swift_test("finish", 'exec "$RUNNER_TEMP/ble_wearable_secure" --self-test-finish-retry'),
        "fr26": swift_test("fr26", 'exec "$RUNNER_TEMP/ble_wearable_secure" --self-test-fr26'),
        "mic1": ('swiftc devices/scripts/ble_mic1.swift -o "$RUNNER_TEMP/ble_mic1"', ()),
        "m4": ('swiftc devices/scripts/ble_m4.swift -o "$RUNNER_TEMP/ble_m4"', ()),
    },
}


def commands(key, primary, *, legacy_signed=False):
    if key in ("signed", "psram", "digest"):
        group, variable = {"signed": ("signed", "lab"), "psram": ("dp", "dp_images"),
                           "digest": ("digest", "images")}[key]
        env = "FR29DP" if group == "dp" else "FR29"
        ota = f'{env}_AB_TEST_IMAGES="${variable}" python3 -B ../../../scripts/guide_cases.py --ota '
        if group == "signed" and not legacy_signed:
            variable = "budget"
        budget = (f'"$RUNNER_TEMP/fr80-model/bin/python" -B ../../../scripts/profile_budget.py {group} '
                  f'"${variable}" >> "$GITHUB_STEP_SUMMARY"')
        return [ota + group, budget] + ([ota + "manifest"] if group == "digest" else [])
    return {
        "stack": [primary, '"$RUNNER_TEMP/fr80-model/bin/python" tools/check_gatt_client_stack.py "${CARGO_TARGET_DIR:-target}/thumbv8m.main-none-eabi/gatt/fr8029dp-heartbeat"'],
        "summaries": ['make external-product PYTHON="$model"',
                      'make peripheral-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"',
                      'make firmware-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"'],
        "policy": ["make supply-chain", "typos --hidden --exclude .git"],
    }.get(key, [primary])


def receipt(name):
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
            print(f"{name}=passed", file=stream)


def fields(job):
    for step, (_, markers) in JOBS[job].items():
        yield step, f"steps.{step}.outcome", "success"
        for marker in markers:
            yield step + "." + marker, f"steps.{step}.outputs.{marker}", "passed"


def summary(job):
    env = "".join("          %s: ${{ %s }}\n" % (variable(key), ref) for key, ref, _ in fields(job))
    return ("      - name: Require execution receipts\n        if: always()\n        env:\n"
            f"{env}        run: python3 -B scripts/assurance.py receipts {job}")


def variable(key):
    return "MF_" + key.replace(".", "_").upper()


def run_link():
    """Only associate a CI run with the checkout actually being verified."""
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    sha = os.environ.get("GITHUB_SHA", "")
    run = os.environ.get("GITHUB_RUN_ID", "")
    attempt = os.environ.get("GITHUB_RUN_ATTEMPT", "")
    if (not re.fullmatch(r"[a-zA-Z0-9_-]+/[a-zA-Z0-9_.-]+", repo)
            or not re.fullmatch("[0-9a-f]{40}", sha)
            or not all(re.fullmatch("[1-9][0-9]*", s) for s in (run, attempt))
            or subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip() != sha):
        raise ValueError("invalid CI run or mismatched checkout")
    # Ignored caches and evidence stay in place. Never print private filenames.
    if subprocess.check_output(["git", "status", "--porcelain=v1", "-z", "--untracked-files=all",
                                "--ignore-submodules=none"], cwd=ROOT):
        raise ValueError("checkout changed during CI; inspect staged, modified or new files")
    url = f"https://github.com/{repo}"
    return f"[{sha}]({url}/commit/{sha}) · [run {run}, attempt {attempt}]({url}/actions/runs/{run}/attempts/{attempt})"


def receipts(job, args):
    expected = [f"{key}={value}" for key, _, value in fields(job)]
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    link = run_link() if os.environ.get("GITHUB_ACTIONS") == "true" else None
    if link and not summary_path:
        raise ValueError("missing CI summary destination")
    if link and job in ci_details.SPECIAL:
        # Retain the run identity for failure analysis only after validating the checkout.
        print(ci_details.identity(os.environ["GITHUB_SHA"], os.environ["GITHUB_RUN_ID"],
                                  os.environ["GITHUB_RUN_ATTEMPT"], job, os.environ["GITHUB_REF"]))
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as stream:
            print(f"### {job} execution", file=stream)
            if link:
                print(link, file=stream)
            if job == "mac-probe-regression":
                print("Self-tests require a .tested receipt. Compile/typecheck only: " +
                      ", ".join(k for k in JOBS[job] if k not in SWIFT_PASS and k not in PREPARATIONS), file=stream)
            count = sum(args.count(item) == 1 for item in expected)
            print(f"{count}/{len(expected)} expected outcomes and receipts matched.", file=stream)
            for item in expected:
                field = item.split("=")[0]
                state = ("skipped" if field + "=skipped" in args else
                         "passed" if args.count(item) == 1 else "missing or failed")
                print(f"- {field} {state}", file=stream)
            print(LIMITS, file=stream)
    if expected != args:
        raise ValueError("missing, skipped or failed CI evidence")


# Keep the separate OTA replay and budget receipts. Review the loop domains
# independently of changes to the shell commands or the guide lock.
DP_STEP_SHA256 = ci_details.budget_compare.BUILD_STEPS["psram"]


def dp_matrix(step):
    """Read only literal for headers of the reviewed block. Never evaluate shell code."""
    runtimes = ("runtime_feature", "", "freertos,")
    roles = ("role", "ble-gatt-peripheral", "ble-gatt-dual")
    slots = ("slot", "A", "B")
    expected = (
        ("features", "spi-panel-probe", "spi-panel-probe,freertos", "psram-display", "psram-display,freertos"),
        ("features", "pwm-backlight,spi-panel-probe", "pwm-backlight,spi-panel-probe,freertos"),
        ("features", "", "freertos", "ble-scan", "freertos,ble-scan", "psram,ble-scan", "freertos,psram,ble-scan",
         "ble-central", "freertos,ble-central", "psram,ble-central", "freertos,psram,ble-central"),
        runtimes, ("field", "command", "result", "fault", "gated_us"),
        ("role", "ble-gatt-client", "ble-gatt-peripheral", "ble-gatt-dual"),
        ("features", "$role", "freertos,$role", "psram,$role", "freertos,psram,$role",
         "$role,ble-service-timing", "freertos,psram,$role,ble-service-timing",
         "$role,psram-display", "freertos,$role,psram-display"),
        ("timing", "", ",ble-service-timing"),
        roles, ("runtime", "bare", "rtos"), slots, ("sequence", "16", "17"),
        roles, runtimes, slots,
    )
    loops = re.findall(r"^ +for (\w+) in (.+); do$", step.replace("\\\n", ""), re.M)
    if tuple((key, *shlex.split(values)) for key, values in loops) != expected:
        raise ValueError("missing, duplicate or changed FR8029DP build matrix entries")
    # The headers alone cannot establish that each build uses its loop variables.
    if sha256(step.rstrip().encode()).hexdigest() != DP_STEP_SHA256:
        raise ValueError("changed FR8029DP build or verification commands")


def workflow(source):
    """Check the repository's locked block-style workflow, not arbitrary YAML."""
    header, separator, jobs = source.partition("\njobs:\n")
    if not header.startswith("name: portable-check\non: [push, pull_request]\n"):
        raise ValueError("unexpected CI triggers")
    if not separator or re.search(r"(?m)^[\x22\x27]?defaults[\x22\x27]?\s*:", header):
        raise ValueError("unexpected top-level defaults")
    all_commands = [line.strip().removeprefix("run: ").removeprefix("- run: ")
                    for line in jobs.splitlines()]
    if __package__:
        from .ci_cases import CASES
    else:
        from ci_cases import CASES
    verified = re.findall(r"(?m)^ +cargo test .+ \| python3 -B (?:\.\./)*scripts/ci_cases.py (\w+)$", jobs)
    if verified != list(CASES) or len(re.findall(r"\bcargo[ \t]+test\b", jobs)) != len(verified):
        raise ValueError("unchecked, reordered or duplicated device tests")
    for group in JOBS.values():
        for key, (primary, _) in group.items():
            if key in PREPARATIONS:
                continue
            if key in JOBS["mac-probe-regression"] or key in DEVICE_GROUPS or key in device_profiles.EXPECTED or key in {"secrets", "python_tests"}:
                if all_commands.count(primary) != 1:
                    raise ValueError("missing or duplicate independent gate")
    chunks = re.split(r"(?m)^  ([a-z-]+):\n", jobs)
    if chunks[0] or chunks[1::2] != list(JOBS):
        raise ValueError("unexpected CI job set")
    for job, body in zip(chunks[1::2], chunks[2::2]):
        if not body.rstrip().endswith("\n" + summary(job)):
            raise ValueError("missing execution summary")
        body = body.rstrip()[:-len(summary(job))]
        if re.search(r"""(?m)^ {4,8}(?:- )?['"]?(?:if|continue-on-error|shell|defaults|strategy|needs)['"]? *:""", body):
            raise ValueError("conditional or non-blocking CI gate")
        seen = []
        for step in re.split(r"(?m)^      - ", body):
            ids = re.findall(r"(?m)^        id: (.+)$", step)
            if not ids and step.startswith(("uses:", "name:", "run:")):
                raise ValueError("unregistered CI step")
            if ids:
                key, = ids
                if key not in JOBS[job]:
                    raise ValueError("unknown gate")
                command = JOBS[job][key][0]
                if key in PREPARATIONS:
                    if (not step.startswith("name: " + command + "\n")
                            or sha256(step.rstrip().encode()).hexdigest() != PREPARATIONS[key]):
                        raise ValueError(f"missing or changed preparation: {key}")
                    seen.append(key)
                    continue
                if job == "device-regression" and key in DEVICE_STEPS:
                    if (not step.startswith("name: " + command + "\n")
                            or all_commands.count("- name: " + command) != 1
                            or sha256(step.rstrip().encode()).hexdigest() != DEVICE_STEPS[key]):
                        raise ValueError(f"changed or duplicate device step: {key}")
                    for line in step.splitlines():
                        command_line = line.strip()
                        if (command_line.startswith(("cargo ", "sh ", "python3 ", "PYTHONPATH="))
                                and all_commands.count(command_line) != 1):
                            raise ValueError(f"duplicate device command: {key}")
                    seen.append(key)
                    continue
                lines = [line.removeprefix("        run: ").removeprefix("          ")
                         for line in step.splitlines() if line.startswith(("        run: ", "          "))]
                if job == "mac-probe-regression" or key in DEVICE_GROUPS or key in device_profiles.EXPECTED or key in {"python_tests", "secrets"}:
                    if lines != [command] or step.splitlines()[-1] != "        run: " + command:
                        raise ValueError("expected a single standalone command")
                if job == "device-regression" and key in ci_details.BUDGET_STEPS.values():
                    capture = ci_details.budget_compare.invocation(key)
                    start = lines.index("|")+2
                    if lines[start:start+1] != [capture] or all_commands.count(capture) != 1:
                        raise ValueError("missing or misplaced build environment capture")
                if key == "psram" and lines[1:5] != [
                        "|", "set -eo pipefail", capture,
                        "cargo test --locked --offline --all-features | python3 -B ../../../scripts/ci_cases.py psram_1"]:
                    raise ValueError("missing DP test evidence")
                last = -1
                copies = {
                    "signed": ('python3 -B ../../../scripts/release_linux.py budget --cache "$RUNNER_TEMP/fr29-linux" '
                               '--out "$budget" --replay-key "$lab/public.sec1"'),
                    "psram": 'if [ "$sequence" = 17 ]; then cp "$dp_elf" "$dp_stem.elf"; fi',
                    "digest": 'cp "$elf" "$images/$runtime-$slot-$role.elf"',
                }
                if key in copies and sum(line.strip() == copies[key] for line in lines) != 1:
                    raise ValueError("missing A/B ELF retention step")
                if key == "stack" and (lines[-3:] != ["|", *commands(key, command)]
                        or "        working-directory: devices/firmware/fr8029dp-bringup" not in step.splitlines()):
                    raise ValueError("expected the standalone GATT build and replay")
                for required in commands(key, command):
                    if lines.count(required) != 1 or lines.index(required) <= last:
                        raise ValueError("missing or reordered gate command")
                    index = lines.index(required)
                    if key in ("signed", "psram", "digest") and last >= 0 and index != last + 1:
                        raise ValueError("OTA tests and budget must run together")
                    last = index
                if key == "psram":
                    dp_matrix(step)
                seen.append(key)
        if seen != list(JOBS[job]):
            raise ValueError("missing, reordered or duplicate gate")
    ci_details.budget_compare.verify_steps(source)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        workflow((ROOT / ".github/workflows/check.yml").read_text())
        contracts()
        receipt("contracts")
    elif sys.argv[1] == "fault-replay":
        replay_cli(sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "device" and sys.argv[2] in DEVICE_GROUPS:
        device_group(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "profile" and sys.argv[2] in device_profiles.EXPECTED:
        profile(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "swift" and sys.argv[2] in SWIFT_PASS:
        swift_result(sys.argv[2], sys.stdin.read())
    elif sys.argv[1:] == ["audit-passed"]:
        receipt("audit")
    elif sys.argv[1] == "receipts":
        job = sys.argv[2]
        receipts(job, [key + "=" + os.environ.get(variable(key), "") for key, _, _ in fields(job)])
    else:
        raise SystemExit("unexpected assurance arguments")
