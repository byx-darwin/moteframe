"""Inspect local build space and expire only recognized rustc incremental units."""
import argparse
import hashlib
import json
import os
import re
import secrets
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGETS = (
    "target", "devices/target",
    "devices/firmware/fr8026d-bringup/target",
    "devices/firmware/fr8029d-bringup/target",
    "devices/firmware/fr8029dp-bringup/target",
    "examples/device-foundation/target", "examples/ui-low-memory/target",
)
RETENTION = 7 * 86400
UNIT = re.compile(r"[a-zA-Z0-9_]+-[a-z0-9]{13}")
SESSION = re.compile(r"s-[a-z0-9]{10}-[a-z0-9]{7}-[a-z0-9]{25}")
LOCK = re.compile(r"s-[a-z0-9]{10}-[a-z0-9]{7}\.lock")
OBJECT = re.compile(r"[a-z0-9]{25}\.o")
DATA = {"dep-graph.bin", "query-cache.bin", "work-products.bin"}


def targets(root):
    for name in TARGETS:
        folder = root / name
        if folder.is_dir() and folder.resolve() == folder and not folder.is_mount():
            yield folder


def report(root):
    folders = list(targets(root))
    if folders:
        print("Allocated KiB per target directory (includes retained evidence)", flush=True)
        sizes = subprocess.check_output(["du", "-sk", *folders], text=True, cwd=root)
        print(sizes, end="")
        total = sum(int(row.split()[0]) for row in sizes.splitlines())
        print(f"Total: {total / 1048576:.2f} GiB")
        if total > 3 * 1048576:
            print("Above the 3 GiB review threshold. Run make cache-prune-dry to see eligible units.")


def open_at(stack, parent, name, *, directory=False, writable=False):
    # Only single path components from a fixed allowlist or a directory listing.
    flags = os.O_RDWR if writable else os.O_RDONLY
    if directory:
        flags |= os.O_DIRECTORY
    fd = os.open(name, flags | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
    stack.callback(os.close, fd)
    if parent is not None and os.fstat(fd).st_dev != os.fstat(parent).st_dev:
        raise ValueError("different filesystem")
    return fd


def lock_profile(profile, stack):
    import fcntl
    for name in (".cargo-build-lock", ".cargo-artifact-lock", ".cargo-lock"):
        try:
            fd = open_at(stack, profile, name, writable=True)
        except FileNotFoundError:
            if name != ".cargo-build-lock":
                continue
            raise
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError("unknown Cargo lock")
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)


@contextmanager
def locked_cache(root, relative):
    # Even a partially acquired set is released before scanning another profile.
    with ExitStack() as stack:
        try:
            fd = open_at(stack, None, root, directory=True)
            for part in relative.parts:
                fd = open_at(stack, fd, part, directory=True)
            cache = open_at(stack, fd, "incremental", directory=True)
            lock_profile(fd, stack)
        except (OSError, ValueError) as exc:
            stack.close()
            if not isinstance(exc, FileNotFoundError) or (root / relative / "incremental").is_dir():
                print("Skipping busy or unrecognized profile:", relative)
            cache = None
        yield cache


def identity(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_mtime_ns)


def inspect_unit(cache, name, stack, cutoff):
    """Pin all directories, reject the whole unit on any unexpected entry."""
    unit = open_at(stack, cache, name, directory=True)
    directories = [(cache, name, unit)]
    files = []
    digest = hashlib.sha256()

    def record(parent, entry, info):
        if info.st_mtime >= cutoff:
            raise ValueError("recent entry")
        digest.update(repr((os.fstat(parent).st_ino, entry, identity(info), info.st_ctime_ns)).encode())

    def inspect_file(parent, entry, lock=False):
        with ExitStack() as handles:
            fd = open_at(handles, parent, entry)
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode):
                raise ValueError("not a regular file")
            magic = os.read(fd, 4)
            if lock:
                valid = info.st_size == 0
            elif OBJECT.fullmatch(entry):
                valid = magic in (b"\xcf\xfa\xed\xfe", b"\x7fELF")
            elif entry == "metadata.rmeta":
                valid = magic == b"rust"
            else:
                valid = entry in DATA and magic == b"RSIC"
            if not valid:
                raise ValueError("foreign file")
            record(parent, entry, info)
            files.append((parent, entry, info))

    record(cache, name, os.fstat(unit))
    for child in sorted(os.listdir(unit)):
        if LOCK.fullmatch(child):
            inspect_file(unit, child, lock=True)
            continue
        if not SESSION.fullmatch(child):
            raise ValueError("unknown or interrupted session")
        session = open_at(stack, unit, child, directory=True)
        directories.append((unit, child, session))
        record(unit, child, os.fstat(session))
        entries = sorted(os.listdir(session))
        if "dep-graph.bin" not in entries:
            raise ValueError("missing dependency graph")
        for entry in entries:
            inspect_file(session, entry)
    if not files or len(directories) == 1:
        raise ValueError("no complete sessions")
    return digest.hexdigest(), files, directories


def remove_unit(files, directories):
    # Never resolve a parent path again. Only remove named entries already
    # inspected through these handles, never recursively erase a directory.
    cache = directories[0][0]
    holding = ".prune-" + secrets.token_hex(16)
    os.mkdir(holding, 0o700, dir_fd=cache)
    with ExitStack() as stack:
        stage = open_at(stack, cache, holding, directory=True)
        try:
            for parent, name, info in files:
                current = os.stat(name, dir_fd=parent, follow_symlinks=False)
                if identity(current) != identity(info):
                    raise ValueError("file replaced")
                # Claim the entry first. POSIX unlink alone cannot condition
                # removal on an inode. Never overwrite a concurrent replacement.
                os.rename(name, "item", src_dir_fd=parent, dst_dir_fd=stage)
                claimed = os.stat("item", dir_fd=stage, follow_symlinks=False)
                if identity(claimed) != identity(info):
                    os.link("item", name, src_dir_fd=stage, dst_dir_fd=parent, follow_symlinks=False)
                    os.unlink("item", dir_fd=stage)
                    raise ValueError("file changed during claim")
                os.unlink("item", dir_fd=stage)
        finally:
            if not os.listdir(stage):
                os.rmdir(holding, dir_fd=cache)
            else:
                print("Preserved unexpected entry in", holding, file=sys.stderr)
    for parent, name, fd in reversed(directories):
        current = os.stat(name, dir_fd=parent, follow_symlinks=False)
        if not os.path.samestat(current, os.fstat(fd)):
            raise ValueError("directory replaced")
        os.rmdir(name, dir_fd=parent)


def reclaimable_bytes(infos):
    """Count allocated blocks once, and only if all hard links are selected."""
    links = {}
    total = 0
    for info in infos:
        key = (info.st_dev, info.st_ino)
        links[key] = links.get(key, 0) + 1
        if links[key] == info.st_nlink:
            total += info.st_blocks * 512
    return total


def scan(root, plan=None):
    # A plan supplies fingerprints only. Never use its contents as paths.
    cutoff = time.time() - RETENTION
    selected = {}
    for target in TARGETS:
        for suffix in ("debug", "thumbv8m.main-none-eabi/debug"):
            relative = Path(target) / suffix
            with locked_cache(root, relative) as cache:
                if cache is None:
                    continue
                infos = []
                count = 0
                for name in sorted(os.listdir(cache)):
                    key = str(relative / "incremental" / name)
                    if not UNIT.fullmatch(name) or (plan is not None and key not in plan):
                        continue
                    with ExitStack() as stack:
                        try:
                            digest, files, dirs = inspect_unit(cache, name, stack, cutoff)
                        except (ValueError, OSError):
                            continue
                        if plan is not None:
                            if digest != plan[key]:
                                continue
                            try:
                                remove_unit(files, dirs)
                            except (ValueError, FileNotFoundError, NotADirectoryError):
                                print("Stopped on changed unit:", key)
                                continue
                        else:
                            infos.extend(info for _, _, info in files)
                        selected[key] = digest
                        count += 1
                if plan is None:
                    size = reclaimable_bytes(infos)
                    print(f"{relative}/incremental: {count} units, estimated {size / 1048576:.2f} MiB")
    return selected


def preview(root):
    plan = scan(root.resolve())
    print(f"Preview: {len(plan)} inactive units older than 7 days", flush=True)
    return plan


def prune(root, plan):
    removed = scan(root.resolve(), plan)
    print(f"Removed {len(removed)} incremental units; skipped {len(plan) - len(removed)}")


def planned_cleanup(root, token):
    tracked = subprocess.check_output(["git", "ls-files", "-z", "--", *TARGETS], cwd=root)
    if tracked:
        sys.exit("Tracked paths in target directories. Review them before pruning.")
    git_dir = subprocess.check_output(["git", "rev-parse", "--absolute-git-dir"], cwd=root, text=True)
    path = Path(git_dir.rstrip("\n")) / "moteframe-cache-preview.json"
    if token is None:
        data = json.dumps({"root": str(root), "units": preview(root)}, sort_keys=True).encode()
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
            try:
                out.write(data)
                out.close()
                os.replace(out.name, path)
            finally:
                Path(out.name).unlink(missing_ok=True)
        print("make cache-prune PLAN=" + hashlib.sha256(data).hexdigest())
        return
    if not re.fullmatch("[a-f0-9]{64}", token):
        sys.exit("Run make cache-prune-dry and supply its PLAN first.")
    try:
        data = path.read_bytes()
    except FileNotFoundError:
        sys.exit("No preview for this checkout. Run make cache-prune-dry.")
    if hashlib.sha256(data).hexdigest() != token:
        sys.exit("Preview changed. Run make cache-prune-dry again.")
    manifest = json.loads(data)
    if manifest["root"] != str(root) or not isinstance(manifest["units"], dict):
        sys.exit("Preview belongs to a different checkout.")
    prune(root, manifest["units"])


def lean(root, make):
    # Keep the parent pinned during cleanup, even if someone replaces target.
    if not shutil.rmtree.avoids_symlink_attacks:
        sys.exit("Lean builds require fd-based directory cleanup.")
    target = root / "target"
    target.mkdir(exist_ok=True)
    with ExitStack() as stack:
        parent = open_at(stack, None, target, directory=True)
        cwd = open_at(stack, None, ".", directory=True)
        os.fchdir(parent)
        stack.callback(os.fchdir, cwd)
        name = Path(tempfile.mkdtemp(prefix="lean.", dir=".")).name
        private = open_at(stack, parent, name, directory=True)
        out = target / name
        try:
            # Command-line assignments win over inherited MAKEFLAGS as well as
            # Cargo environment/config settings, including split build dirs.
            subprocess.run([make, "check", "build", "MOTEFRAME_CHECK_DIR=target/" + name,
                            "CARGO_TARGET_DIR=" + str(out / "cargo"),
                            "CARGO_BUILD_BUILD_DIR=" + str(out / "obj"),
                            "PYTHONDONTWRITEBYTECODE=1"], cwd=root, check=True)
            subprocess.run(["du", "-sk", name], check=True)
        finally:
            # Claim the private tree before checking identity so that a
            # replacement at the public build path cannot be erased.
            if not os.path.samestat(os.fstat(private), os.stat(name, follow_symlinks=False)):
                sys.exit("Lean directory changed; refusing cleanup.")
            staging = Path(tempfile.mkdtemp(prefix=".retire-", dir="."))
            claimed = staging / "output"
            os.rename(name, claimed)
            if not os.path.samestat(os.fstat(private), claimed.lstat()):
                sys.exit(f"Lean directory changed; preserved in target/{staging.name}")
            shutil.rmtree(staging)



def interrupted(signum, _frame):
    raise SystemExit(128 + signum)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["report", "preview", "prune", "lean"])
    parser.add_argument("token", nargs="?", default="")
    args = parser.parse_args()
    if args.action == "report":
        report(ROOT)
    elif args.action == "lean":
        for sig in (signal.SIGHUP, signal.SIGTERM):
            signal.signal(sig, interrupted)
        try:
            lean(ROOT, args.token or "make")
        except subprocess.CalledProcessError as exc:
            sys.exit(exc.returncode)
    elif os.name == "posix":
        planned_cleanup(ROOT, args.token if args.action == "prune" else None)
    else:
        sys.exit("Pruning requires Unix Cargo file locks")


if __name__ == "__main__":
    main()
