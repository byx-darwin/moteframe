"""Pinned Linux side of release_linux.py. No host configuration or private keys."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys

LOCK_SHA256 = "6f52914d20973167cb6701e448172262d0bd51007482391c63af567513130d86"
FW = "devices/firmware/fr8029d-bringup"
PROFILES = tuple(f"{runtime}-{slot}-{role}" for runtime in ("bare", "freertos")
                 for role in ("peripheral", "dual") for slot in ("a", "b"))


def digest(blob):
    return sha256(blob).hexdigest()


def read_lock(path):
    blob = path.read_bytes()
    if digest(blob) != LOCK_SHA256:
        raise ValueError("unexpected Linux toolchain lock")
    return json.loads(blob)


LOCK = read_lock(Path(__file__).with_name("release-linux.lock.json"))
SYSROOT = "/usr/local/rustup/toolchains/" + LOCK["tools"]["rustc"] + "-" + LOCK["host"]


PROOF = "MoteFrame Linux signed v1 "


def proof(context, rows):
    revision, run, attempt = context
    return PROOF + " ".join([revision, run, attempt, LOCK_SHA256, digest(json.dumps(rows, sort_keys=True).encode())])


def vendor_digest(folder):
    # Unlike registry archives, the Git packages in Cargo.lock carry no tarball checksum.
    files = {}
    for path in folder.rglob("*"):
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError("unexpected vendor entry")
        if path.is_file():
            files[path.relative_to(folder).as_posix()] = digest(path.read_bytes())
    return digest(json.dumps(files, sort_keys=True).encode())


def verify_vendor(folder, config):
    if (folder.is_symlink() or config.is_symlink() or digest(config.read_bytes()) != LOCK["config_sha256"]
            or vendor_digest(folder) != LOCK["vendor_sha256"]):
        raise ValueError("vendor source or Cargo configuration differs from the reviewed lock")


def signed_rows(images):
    result = {}
    for row in images:
        name = "-".join([row["runtime"], row["slot"], row["profile"].removeprefix("signed-")])
        if name in result or name not in PROFILES:
            raise ValueError("unexpected or duplicate signed profile")
        result[name] = (row["elf_sha256"], row["bytes"]["load"])
    if len(result) != len(PROFILES):
        raise ValueError("incomplete Linux budget")
    return result


def verify_file(path, item):
    if (path.is_symlink() or not path.is_file() or path.stat().st_size != item["size"]
            or digest(path.read_bytes()) != item["sha256"]):
        raise ValueError(f"missing or corrupt input: {path.name}")


def flags(profile):
    if profile not in PROFILES:
        raise ValueError("unrecognized FR8029D profile")
    runtime, slot, role = profile.split("-")
    feature = "ble-peripheral-signed" if role == "peripheral" else "ble-dual-role-signed"
    extra = ",ble-gatt-freertos" if runtime == "freertos" else ""
    return f"{feature},boot-slot-{slot}{extra}"


def plan(name, sequence, replay):
    if replay:
        # One target directory. Invalidate build.rs across key and sequence changes.
        return [(name, "public", sequence), ("replay/"+name+"-old", "replay", 1),
                ("replay/"+name, "replay", 2), ("repeat/"+name, "public", sequence)]
    return [(name, "public", sequence)]


def output(*args):
    return subprocess.check_output(args, text=True, timeout=30).strip()


def rust_tools():
    tools = {}
    for binary in ("rustc", "cargo"):
        facts = dict(line.split(": ", 1) for line in output(binary, "-Vv").splitlines()[1:] if ": " in line)
        if facts["commit-hash"] != LOCK[binary+"_commit"] or facts["host"] != LOCK["host"]:
            raise ValueError("wrong Linux Rust host or revision")
        tools[binary] = facts["release"]
    if output("rustc", "--print", "sysroot") != SYSROOT:
        raise ValueError("wrong Linux Rust toolchain location")
    lib = Path(SYSROOT)/"lib/rustlib"
    lld = lib/LOCK["host"]/"bin/rust-lld"
    tools["rust-lld"] = output(lld, "-flavor", "gnu", "--version").split()[1]
    target = lib/LOCK["target"]/"lib"
    if {p.name: digest(p.read_bytes()) for p in target.iterdir()} != LOCK["target_libs"]:
        raise ValueError("unexpected Rust ARM target")
    return tools


def compiler():
    # Only the signed Ubuntu archive's reviewed packages. Extract, never install.
    for name, item in LOCK["ubuntu"].items():
        package = Path("/packages")/(name+".deb")
        verify_file(package, item)
        subprocess.run(["dpkg-deb", "--extract", package, "/tmp/ubuntu"], check=True, timeout=90)
    wrapper = Path("/tmp/clang")
    wrapper.write_text("""#!/bin/sh
set -eu
t=/tmp/ubuntu/usr/lib/x86_64-linux-gnu
l=/tmp/ubuntu/usr/lib/llvm-21
exec "$t/ld-linux-x86-64.so.2" --inhibit-cache --library-path "$t:$l/lib" \\
    "$l/bin/clang" -resource-dir="$l/lib/clang/21" "$@"
""")
    wrapper.chmod(0o700)
    version = output(wrapper, "--version").splitlines()[0]
    if not version.startswith("Ubuntu clang version "):
        raise ValueError("unexpected Clang distribution")
    return version.split()[3]


def check_public(path):
    # OpenSSL validates the supplied uncompressed SEC1 point on prime256v1.
    point = path.read_bytes()
    if len(point) != 65 or point[0] != 4:
        raise ValueError("expected an uncompressed public point")
    spki = bytes.fromhex("3059301306072a8648ce3d020106082a8648ce3d030107034200") + point
    subprocess.run(["openssl", "pkey", "-pubin", "-inform", "DER", "-pubcheck", "-noout"],
                   input=spki, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=15)


def link(inputs):
    config = Path("/inputs/config.toml")
    verify_vendor(Path("/vendor"), config)
    Path("/home/runner/.cargo/config.toml").write_bytes(config.read_bytes())
    root = Path(LOCK["root"])/FW
    os.chdir(root)
    if Path.cwd() != root or output("git", "-C", "/kernel", "rev-parse", "HEAD") != LOCK["kernel"]:
        raise ValueError("unexpected working tree or FreeRTOS revision")
    env = dict(os.environ, FREERTOS_KERNEL_DIR="/kernel", FREERTOS_CLANG="/tmp/clang",
               FR29_OTA_DEVICE_ID=inputs["device_id"], FR29_RELEASE_CLASS=inputs["release_class"])
    elf = Path("/target")/LOCK["target"]/"release/fr8029d-ble-adv"
    for key in ("public", "replay") if inputs["replay"] else ("public",):
        check_public(Path("/inputs")/(key+".sec1"))
    for name in inputs["profiles"]:
        features = flags(name)
        role = name.split("-")[2]
        for stem, key, sequence in plan(name, inputs["sequence"], inputs["replay"]):
            print("Linking", stem, flush=True)
            env.update(FR29_RELEASE_PUBLIC_KEY=f"/inputs/{key}.sec1", FR29_RELEASE_SEQUENCE=str(sequence))
            subprocess.run(["sh", "build-radio.sh", "--role", role, "--offline", "--features", features],
                           env=env, check=True, timeout=1200)
            dest = Path("/results")/(stem+".elf")
            dest.parent.mkdir(exist_ok=True)
            with dest.open("xb") as out:
                out.write(elf.read_bytes())


def main():
    os.umask(0o077)
    os.environ.clear()
    os.environ.update(PATH=SYSROOT+"/bin:/usr/bin:/bin", HOME="/home/runner", LC_ALL="C", TZ="UTC",
                      CARGO_HOME="/home/runner/.cargo", CARGO_TARGET_DIR="/target",
                      CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="6", CARGO_NET_OFFLINE="true",
                      CARGO_TERM_COLOR="never", RUSTUP_AUTO_INSTALL="0", RUSTUP_NO_UPDATE_CHECK="1")
    tools = rust_tools()
    tools["clang"] = compiler()
    if tools != LOCK["tools"] or output("uname", "-sm") != "Linux x86_64":
        raise ValueError("compiler or platform drift")
    if sys.argv[1:] == ["probe"]:
        print(json.dumps(tools))
    elif sys.argv[1:] == ["link"]:
        link(json.loads(Path("/inputs/request.json").read_bytes()))
        Path("/results/tools.json").write_text(json.dumps(tools, sort_keys=True)+"\n")
    else:
        raise ValueError("expected probe or link")


if __name__ == "__main__":
    main()
