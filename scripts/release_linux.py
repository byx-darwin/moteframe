#!/usr/bin/env python3
"""Prepare or reproduce FR8029D signed links. No signing, publishing or device access."""
import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
if not __package__:
    sys.path.insert(0, str(ROOT))
from scripts import acceptance, budget_compare as reference, release_link as link

LOCK = link.LOCK
FW = ROOT/link.FW
ARCHIVE = "https://archive.ubuntu.com/ubuntu/"
SOURCES = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates", "devices")
DRIVERS = (
    "scripts/release_linux.py", "scripts/release_link.py", "scripts/release-linux.lock.json",
    "scripts/profile_budget.py", "scripts/budget_compare.py", "scripts/acceptance.py",
    "scripts/contract_review.py", "scripts/cargo_changes.py", "scripts/delivery.py", "scripts/arm_image.py",
    "devices/scripts/firmware_budget.py", link.FW+"/tools/pack_boot_v2.py",
    link.FW+"/tools/pack_probe.py", link.FW+"/tools/gatt_notify_memory.py",
)


def offline_env():
    # Host-side metadata and local clones must not select an external tree, pull missing
    # blobs, run global hooks or let a rustup proxy install a missing toolchain.
    env = {k: os.environ[k] for k in ("HOME", "PATH", "CARGO_HOME", "RUSTUP_HOME", "TMPDIR") if k in os.environ}
    env.update(CARGO_NET_OFFLINE="true", RUSTUP_AUTO_INSTALL="0", RUSTUP_NO_UPDATE_CHECK="1",
               RUSTUP_TOOLCHAIN=LOCK["tools"]["rustc"], GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_OPTIONAL_LOCKS="0", GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL="file",
               GIT_NO_REPLACE_OBJECTS="1", GIT_TERMINAL_PROMPT="0", GIT_CONFIG_COUNT="1",
               GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull)
    return env


def text(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=90, stderr=subprocess.PIPE,
                                   env=None if args[0] == "docker" else offline_env()).strip()


def local_docker():
    # Docker bind mounts must refer to this machine, including Docker Desktop.
    endpoint = os.environ.get("DOCKER_HOST") if not os.environ.get("DOCKER_CONTEXT") else None
    if not endpoint:
        endpoint = text("docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}")
    if not endpoint.startswith("unix:///"):
        raise ValueError("use a local Docker socket")
    return ["docker", "--host", endpoint]


def run_container(docker, args, work, *, timeout):
    # Docker --rm handles normal exits. Killing the client alone can leave a running
    # container after a timeout. Only the CLI writes this file, outside all mounts.
    cid = work/"container.id"
    try:
        return subprocess.run([*docker, "run", "--cidfile", cid, *args[1:]], timeout=timeout, check=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout
    except (subprocess.TimeoutExpired, KeyboardInterrupt):
        removed = False
        try:
            token = cid.read_text().strip() if cid.is_file() and not cid.is_symlink() else ""
            if re.fullmatch("[a-f0-9]{64}", token):
                result = subprocess.run([*docker, "rm", "-f", token], timeout=30,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                removed = result.returncode == 0 or b"no such container" in result.stderr.lower()
        except (OSError, subprocess.TimeoutExpired, UnicodeError):
            pass
        if not removed:
            print("error: could not confirm container cleanup on the local Docker host", file=sys.stderr)
        raise


def download(cache, name):
    item = LOCK["ubuntu"][name]
    target = cache/(name+".deb")
    if not target.exists() and not target.is_symlink():
        with tempfile.TemporaryDirectory(dir=cache) as temp:
            partial = Path(temp)/target.name
            subprocess.run(["curl", "-q", "--proto", "=https", "-fsS", "--retry", "2",
                            "--connect-timeout", "15", "--max-time", "240",
                            "--max-filesize", str(item["size"]), "-o", partial, ARCHIVE+item["path"]],
                           check=True, stderr=subprocess.PIPE)
            link.verify_file(partial, item)
            os.link(partial, target)
    link.verify_file(target, item)


def prepare(cache):
    # The only online mode. No workspace, credentials or build inputs are mounted.
    docker = local_docker()
    with tempfile.TemporaryDirectory() as temp:
        run_container(docker, ["run", "--rm", "--platform="+LOCK["platform"], "--pull=missing", "--network=none",
                               "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
                               LOCK["image"], "true"], Path(temp), timeout=900)
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(lambda name: download(cache, name), LOCK["ubuntu"]))
    print(f'Prepared {len(LOCK["ubuntu"])} verified Ubuntu packages and the pinned Linux image.')


def stage_packages(cache, dest):
    dest.mkdir()
    for name, item in LOCK["ubuntu"].items():
        source = cache/(name+".deb")
        link.verify_file(source, item)
        shutil.copyfile(source, dest/source.name)


def stage_tools(work, cache):
    for name in ("release_link.py", "release-linux.lock.json"):
        shutil.copyfile(ROOT/"scripts"/name, work/name)
    stage_packages(cache, work/"packages")
    sysroot = Path(text("rustc", "--print", "sysroot"))
    std = sysroot/"lib/rustlib"/LOCK["target"]/"lib"
    dest = work/"arm/lib"
    dest.mkdir(parents=True)
    for name, expected in LOCK["target_libs"].items():
        blob = (std/name).read_bytes()
        if link.digest(blob) != expected:
            raise ValueError("host Rust target differs from the reviewed ARM library")
        (dest/name).write_bytes(blob)


def container(work, *, probe):
    if "," in str(work):
        raise ValueError("Docker bind paths cannot contain commas")
    cmd = ["run", "--rm", "--platform="+LOCK["platform"], "--network=none", "--pull=never",
           "--read-only", "--cap-drop=ALL", "--security-opt=no-new-privileges",
           "--user", f"{os.getuid()}:{os.getgid()}", "--tmpfs", "/tmp:exec,nosuid,size=768m"]
    mounts = {"release_link.py": "/driver/release_link.py", "release-linux.lock.json": "/driver/release-linux.lock.json",
              "packages": "/packages", "arm": f'{link.SYSROOT}/lib/rustlib/{LOCK["target"]}'}
    if not probe:
        cmd.extend(["--tmpfs", "/target:exec,nosuid,size=2g",
                    "--tmpfs", "/home/runner/.cargo:rw,nosuid,size=32m"])
        mounts.update(source=LOCK["root"], vendor="/vendor", kernel="/kernel",
                      inputs="/inputs", results="/results")
    for name, dest in mounts.items():
        mode = "" if name == "results" else ",readonly"
        cmd.extend(["--mount", f"type=bind,src={work/name},dst={dest}{mode}"])
    return [*cmd, LOCK["image"], "python3", "-I", "-B", "/driver/release_link.py",
            "probe" if probe else "link"]


def probe(cache):
    docker = local_docker()
    with tempfile.TemporaryDirectory(dir=cache) as temp:
        work = Path(temp).resolve()
        stage_tools(work, cache)
        return json.loads(run_container(docker, container(work, probe=True), work, timeout=300))


def in_checkout(path):
    # POSIX string comparisons alone miss case aliases on common macOS volumes.
    resolved = path.resolve()
    return any(p.exists() and p.samefile(ROOT) for p in (resolved, *resolved.parents))


def driver_digest(rev=None):
    # Host packers and validators run outside the archived firmware tree. Index flags
    # and clean filters can hide changes from git status, so compare raw bytes too.
    hashes = {}
    for name in DRIVERS:
        path = ROOT/name
        if path.resolve() != path or not path.is_file():
            raise ValueError("missing or redirected release tool")
        raw = path.read_bytes()
        if rev and raw != subprocess.check_output(
                ["git", "cat-file", "blob", rev+":"+name], cwd=ROOT, env=offline_env(),
                timeout=30, stderr=subprocess.PIPE):
            raise ValueError("uncommitted release tool content")
        hashes[name] = link.digest(raw)
    return link.digest(json.dumps(hashes, sort_keys=True).encode())


def revision(*, candidate=False):
    rev = text("git", "rev-parse", "--verify", "HEAD")
    if not re.fullmatch("[0-9a-f]{40}", rev) or os.environ.get("GITHUB_SHA", rev) != rev:
        raise ValueError("checkout does not match the requested CI revision")
    paths = (*SOURCES, "scripts") if candidate else SOURCES
    if text("git", "status", "--porcelain", "--untracked-files=all", "--", *paths):
        raise ValueError("commit or isolate dirty source or release tooling before linking")
    return rev


def snapshot(work, rev):
    # Only committed sources. Do not share the worktree, ignored bench runs or ~/.cargo.
    source = work/"source"
    source.mkdir()
    env = offline_env()
    archive = subprocess.check_output(["git", "archive", rev, "--", *SOURCES], cwd=ROOT, env=env,
                                      timeout=120, stderr=subprocess.PIPE)
    subprocess.run(["tar", "-xf", "-", "-C", source], input=archive, env=env, timeout=90,
                   stderr=subprocess.PIPE, check=True)
    kernel = Path(os.environ.get("FREERTOS_KERNEL_DIR", ROOT/"devices/target/fr8029d-freertos/kernel")).resolve()
    if (text("git", "rev-parse", "HEAD", cwd=kernel) != LOCK["kernel"] or
            text("git", "status", "--porcelain", "--untracked-files=all", "--ignored=matching", cwd=kernel)):
        raise ValueError("expected clean pinned FreeRTOS V11.2.0")
    # Preserve the kernel Git identity required by verify.rs without sharing local config or remotes.
    dest = work/"kernel"
    dest.mkdir()
    text("git", "init", "-q", "--template=", cwd=dest)
    if not dest.samefile(text("git", "rev-parse", "--show-toplevel", cwd=dest)):
        raise ValueError("temporary kernel checkout redirected")
    text("git", "fetch", "-q", "--no-tags", "--no-write-fetch-head", "--depth=1", kernel, LOCK["kernel"], cwd=dest)
    text("git", "checkout", "-q", "--detach", LOCK["kernel"], cwd=dest)


def vendor(work):
    # The host Cargo only supplies locked sources. Its flags, wrappers and target caches stay outside.
    root = work/"source"
    manifest = link.FW+"/Cargo.toml"
    env = offline_env()

    def cargo(cmd, *opts):
        return subprocess.check_output(["cargo", cmd, "--frozen", "--manifest-path", manifest, *opts],
                                       cwd=root, env=env, stderr=subprocess.PIPE, text=True, timeout=240)

    meta = json.loads(cargo("metadata", "--all-features", "--format-version=1"))
    trouble, = [p for p in meta["packages"] if p["name"] == "trouble-host"
                and p["source"].endswith("#"+LOCK["trouble"])]
    config = cargo("vendor", "--respect-source-config", "--versioned-dirs", "../vendor")
    old = 'directory = "../vendor"'
    if config.count(old) != 1:
        raise ValueError("unexpected Cargo vendor configuration")
    (work/"inputs/config.toml").write_text(config.replace(old, 'directory = "/vendor"'))
    # trouble-host includes ../README.md, which cargo vendor omits.
    readme = (Path(trouble["manifest_path"]).parents[1]/"README.md").read_bytes()
    if link.digest(readme) != LOCK["trouble_readme"]:
        raise ValueError("expected the reviewed trouble-host README")
    (work/"vendor/README.md").write_bytes(readme)
    link.verify_vendor(work/"vendor", work/"inputs/config.toml")


def public_point(path):
    if not path.is_file() or path.is_symlink() or path.stat().st_size != 65:
        raise ValueError("expected a regular 65-byte SEC1 file")
    data = path.read_bytes()
    if data[:1] != b"\x04" or data == reference.SIGNED_KEY:
        raise ValueError("use an independent uncompressed public key")
    return data


def request(identity=None, profile=None, replay_key=None):
    if identity is None:
        if profile is not None:
            raise ValueError("budget requires the entire eight-image matrix")
        inputs = reference.signed_inputs()
        del inputs["public_sha256"]
        public = reference.SIGNED_KEY
    else:
        if replay_key is not None or profile not in link.PROFILES or in_checkout(identity):
            raise ValueError("use a private external identity and one release profile")
        inputs = acceptance.load(identity/"identity.json")
        if (not isinstance(inputs, dict) or set(inputs) != {"device_id", "release_class", "sequence"}
                or type(inputs["sequence"]) is not int or not 1 <= inputs["sequence"] <= 0xffffffff):
            raise ValueError("invalid release parameters")
        for field, size in (("device_id", 8), ("release_class", 16)):
            value = inputs[field]
            if (not isinstance(value, str) or not re.fullmatch("[a-fA-F0-9]{%d}" % (size*2), value)
                    or value.lower() in ("00"*size, "ff"*size, reference.signed_inputs()[field])):
                raise ValueError("invalid, reserved or synthetic release identity")
        public = public_point(identity/"public.sec1")
    keys = {"public": public}
    if replay_key is not None:
        keys["replay"] = public_point(replay_key)
    return dict(inputs, profiles=[profile] if profile else list(link.PROFILES), replay=replay_key is not None), keys


def baseline(archive, rev):
    if archive.get("schema") != 4 or archive.get("revision") != rev:
        raise ValueError("expected a V4 budget for this checkout")
    _, _, producers = reference.ledger(archive, {})
    if producers["signed"] != dict(host=LOCK["host"], tools=LOCK["tools"], signed_inputs=reference.signed_inputs()):
        raise ValueError("different signed producer or public inputs")
    return link.signed_rows(archive["groups"]["signed"])


def compare(expected, observed):
    if set(expected) != set(link.PROFILES) or set(observed) != set(expected):
        raise ValueError("incomplete signed inventory")
    for name in link.PROFILES:
        if expected[name] != observed[name]:
            raise ValueError(f"ELF or Flash mismatch: {name}")


def unpack(blob, name, inputs, key, sequence):
    from scripts.profile_budget import check_signed_binding
    sys.path.insert(0, str(FW/"tools"))
    try:
        from pack_boot_v2 import ELF_HEADER, SLOT_A, SLOT_B, elf_sections_and_symbols, linked_payload, release_manifest
    finally:
        sys.path.pop(0)

    runtime, slot, role = name.split("-")
    rtos, dual = runtime == "freertos", role == "dual"
    payload = linked_payload(blob, SLOT_A if slot == "a" else SLOT_B)
    values = {k: v[0] for k, v in elf_sections_and_symbols(blob, ELF_HEADER.unpack_from(blob))[2].items()}
    if (not values.get("__gatt_signed_release") or not values.get("__gatt_dle")
            or bool(values.get("__gatt_freertos")) != rtos or bool(values.get("__gatt_dual_role")) != dual):
        raise ValueError(f"wrong signed image configuration: {name}")
    release_class = bytes.fromhex(inputs["release_class"])
    check_signed_binding(values, payload, rtos, dual, slot, key,
                         bytes.fromhex(inputs["device_id"]), release_class, sequence)
    return payload, release_manifest(blob, release_class, sequence)


def collect(work, inputs, keys):
    # Inspect the linked bytes on the host before exporting anything. Never trust a filename alone.
    raw, dest = work/"results", work/"checked"
    if acceptance.load(raw/"tools.json") != LOCK["tools"]:
        raise ValueError("wrong Linux compiler versions")
    dest.mkdir()
    images = {}
    for name in inputs["profiles"]:
        for stem, key, sequence in link.plan(name, inputs["sequence"], inputs["replay"]):
            path = raw/(stem+".elf")
            if not path.is_file() or path.is_symlink() or path.stat().st_size > 8*1024*1024:
                raise ValueError(f"missing or invalid linked file: {stem}")
            elf = path.read_bytes()
            payload, manifest = unpack(elf, name, inputs, keys[key], sequence)
            if stem == name:
                images[name] = dict(elf_sha256=link.digest(elf), load=len(payload),
                                    payload_sha256=link.digest(payload), manifest_sha256=link.digest(manifest))
            elif stem.startswith("repeat/") and (path.samefile(raw/(name+".elf")) or
                                                  elf != (dest/(name+".elf")).read_bytes()):
                raise ValueError(f"signed repeat mismatch: {name}")
            pieces = {".bin": payload, ".manifest": manifest}
            if key == "public":
                pieces[".elf"] = elf
            for suffix, blob in pieces.items():
                out = dest/(stem+suffix)
                out.parent.mkdir(exist_ok=True)
                with out.open("xb") as stream:
                    stream.write(blob)
    return images


def export(staged, out, report):
    # Finish all writes before exposing the result. Reserve the destination exclusively,
    # then replace only the new empty directory on this filesystem in a single rename.
    if out.is_symlink() or out.exists():
        raise FileExistsError("output already exists")
    with (staged/"report.json").open("x") as stream:
        json.dump(report, stream, sort_keys=True, indent=2)
        stream.write("\n")
    out.mkdir(mode=0o700)
    try:
        staged.replace(out)
    except OSError:
        out.rmdir()
        raise


def build(cache, out, *, identity=None, profile=None, replay_key=None, against=None):
    docker = local_docker()
    if out.exists() or out.is_symlink():
        raise ValueError("use a new output directory")
    if identity is not None and (against or in_checkout(out)):
        raise ValueError("release candidates require private output and no synthetic baseline")
    rev = revision(candidate=identity is not None)
    candidate_rev = rev if identity is not None else None
    driver = driver_digest(candidate_rev)
    context = reference.build_context() if replay_key and os.environ.get("GITHUB_ACTIONS") == "true" else None
    inputs, keys = request(identity, profile, replay_key)
    expected = baseline(acceptance.load(against), rev) if against else None
    out.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".fr29-", dir=out.parent) as temp:
        work = Path(temp).resolve()
        stage_tools(work, cache)
        snapshot(work, rev)
        (work/"inputs").mkdir()
        (work/"results").mkdir()
        vendor(work)
        for key, point in keys.items():
            (work/"inputs"/(key+".sec1")).write_bytes(point)
        (work/"inputs/request.json").write_text(json.dumps(inputs))
        run_container(docker, container(work, probe=False), work, timeout=3600)
        images = collect(work, inputs, keys)
        rows = {k: (v["elf_sha256"], v["load"]) for k, v in images.items()}
        if expected is not None:
            compare(expected, rows)
        if revision(candidate=identity is not None) != rev or driver_digest(candidate_rev) != driver:
            raise ValueError("source or release tooling changed during build")
        report = dict(revision=rev, mode="candidate" if identity else "budget", lock_sha256=link.LOCK_SHA256,
                      driver_sha256=driver, vendor_sha256=LOCK["vendor_sha256"],
                      image=LOCK["image"], root=LOCK["root"], tools=LOCK["tools"], platform=LOCK["platform"],
                      target=LOCK["target"], kernel=LOCK["kernel"], public_sha256=link.digest(keys["public"]),
                      sequence=inputs["sequence"], repeat=inputs["replay"], images=images)
        export(work/"checked", out, report)
    if context:
        print(link.proof(context, rows), flush=True)
    else:
        for name, (digest, size) in sorted(rows.items()):
            print(f"{name}  {size} B  {digest}")
    if expected is not None:
        print("8/8 ELF digests and Flash lengths match the V4 archive.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="action", required=True)
    for name in ("prepare", "budget", "candidate"):
        mode = modes.add_parser(name)
        mode.add_argument("--cache", type=Path, required=True, help="private directory for pinned Ubuntu packages")
        if name != "prepare":
            mode.add_argument("--out", type=Path, required=True, help="new result directory")
        if name == "budget":
            mode.add_argument("--against", type=Path, help="check this revision's full V4 ledger")
            mode.add_argument("--replay-key", type=Path, help="CI only, independent ephemeral public point")
        if name == "candidate":
            mode.add_argument("--identity", type=Path, required=True, help="external identity.json and public.sec1")
            mode.add_argument("--profile", choices=link.PROFILES, required=True)
    options = vars(parser.parse_args())
    if options.pop("action") == "prepare":
        prepare(**options)
    else:
        build(**options)


if __name__ == "__main__":
    os.umask(0o077)
    if sys.version_info < (3, 11):
        sys.exit("error: use Python 3.11 or newer for the FR8029D release tools.")
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(f"error: Linux release command {Path(error.cmd[0]).name} failed (exit {error.returncode}).")
    except (ValueError, OSError, KeyError, TypeError, AttributeError, subprocess.TimeoutExpired) as error:
        # Do not echo process arguments, private paths or JSON contents.
        reason = str(error) if type(error) is ValueError else f"Invalid Linux release input ({type(error).__name__})."
        sys.exit("error: "+reason)
