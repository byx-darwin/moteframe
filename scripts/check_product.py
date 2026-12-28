"""Exercise public consumers outside the framework workspace, using frozen inputs."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

if __package__:
    from .arm_image import check_elf
else:
    from arm_image import check_elf

ROOT = Path(__file__).resolve().parents[1]
DP = ROOT / "devices/firmware/fr8029dp-bringup"
TARGET = "thumbv8m.main-none-eabi"


def fingerprint():
    # Include pending sources, not ignored captures or build caches.
    git = ["git", "-C", str(ROOT)]
    head = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    files = subprocess.check_output(git + ["ls-files", "-co", "--exclude-standard", "-z"])
    digest = hashlib.sha256()
    for filename in sorted(set(files.split(b"\0")) - {b""}):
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


def prepare(work, source, lock, relative, dependency, *, arm=False):
    (work / "src").mkdir(parents=True)
    shutil.copyfile(source / "src/main.rs", work / "src/main.rs")
    shutil.copyfile(lock, work / "Cargo.lock")
    text = (source / "Cargo.toml").read_text()
    needle = f'path = "{relative}"'
    if text.count(needle) != 1:
        raise ValueError("ambiguous product path")
    text = text.replace(needle, "path = " + json.dumps(str(dependency), ensure_ascii=False))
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
            arm_product(base / "arm", env)
            check_conflict(base / "arm", env)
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
