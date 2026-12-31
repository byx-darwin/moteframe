"""Optional macOS probe for actual project skill discovery, without a model or network."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time

if __package__:
    from . import check_skills
else:
    import check_skills

OFFLINE = ["/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny network*)"]


def request(server, method, params, index=None):
    packet = {"method": method, "params": params}
    if index is not None:
        packet["id"] = index
    server.stdin.write(json.dumps(packet).encode() + b"\n")
    server.stdin.flush()
    if index is None:
        return
    # Ignore notifications. Bound both the wait and the total input per call.
    end = time.monotonic() + 15
    pending, remaining = b"", 1024 * 1024
    while remaining and select.select([server.stdout], [], [], max(0, end - time.monotonic()))[0]:
        chunk = os.read(server.stdout.fileno(), min(65536, remaining))
        if not chunk:
            break
        remaining -= len(chunk)
        *lines, pending = (pending + chunk).split(b"\n")
        for line in lines:
            reply = json.loads(line)
            if reply.get("id") == index and "method" not in reply:
                return reply["result"]
    raise ValueError("missing host response")


def discover(cli, product, env):
    args = [*OFFLINE, cli, "app-server", "--stdio", "--disable", "apps", "--disable", "plugins",
            "--disable", "remote_plugin", "--disable", "api_key_model_discovery",
            "-c", "analytics.enabled=false", "-c", "check_for_update_on_startup=false"]
    with subprocess.Popen(args, cwd=product, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as server:
        try:
            request(server, "initialize", {"clientInfo": {"name": "mf_discovery", "version": "1"}}, 1)
            request(server, "initialized", {})
            result = request(server, "skills/list", {"cwds": [str(product)], "forceReload": True}, 2)
            server.stdin.close()
            if server.wait(timeout=5):
                raise ValueError("host exit")
        finally:
            if server.poll() is None:
                server.kill()
    entry, = result["data"]
    if entry["cwd"] != str(product) or entry["errors"] != []:
        raise ValueError("host discovery errors")
    return entry["skills"]


def verify(rows, checkout, expected, local):
    paths = {name: checkout / check_skills.GUIDES / name / "SKILL.md" for name in expected}
    paths["local-demo"] = local
    seen = set()
    for row in rows:
        name = row["name"]
        if name not in paths and row["scope"] != "repo":
            continue
        path = Path(row["path"])
        if (row["scope"] != "repo" or row["enabled"] is not True
                or name in seen or path != paths.get(name)):
            raise ValueError("unexpected skill discovery")
        seen.add(name)
        if name in expected:
            body = path.read_bytes()
            if hashlib.sha256(body).hexdigest() != expected[name]:
                raise ValueError("unexpected skill content")
            check_skills.check_links(checkout, path, body.decode("utf-8"))
    if seen != paths.keys():
        raise ValueError("missing skill")


def install_package(base, product, env, package, sha256, rev):
    # Run the receiver independently, then check it again after relocating the product.
    tool = base / "skill_package.py"
    archive = base / "skills.zip"
    shutil.copyfile(Path(__file__).with_name(tool.name), tool)
    shutil.copyfile(package, archive)
    for action in ("install", "check"):
        if action == "check":
            dest = base / "new location" / "product"
            dest.parent.mkdir()
            product = product.rename(dest)
        args = [*OFFLINE, sys.executable, "-I", "-B", tool, action, "--package", archive,
                "--sha256", sha256, "--rev", rev, "--product", product]
        subprocess.run(args, cwd=base, env=dict(env, PATH=""), check=True, timeout=60,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    if any(path.is_symlink() for path in product.rglob("*")):
        raise ValueError("unexpected product link")
    agents = product / ".agents"
    lock = json.loads((agents / "skills.lock").read_bytes())
    files = json.loads((agents / "moteframe/manifest.json").read_bytes())["files"]
    names = lock["skills"]
    if lock["revision"] != rev or not isinstance(names, dict) or not names or "local-demo" in names:
        raise ValueError("invalid package selection")
    expected = {name: files[f"skills/{name}/SKILL.md"] for name in names}
    return product, expected


def probe(cli, base, checkout, rev, *, package=None, sha256=None):
    home, codex, product = base / "home", base / "codex", base / "product"
    for path in (home, codex, product):
        path.mkdir()
    env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "CODEX_HOME": str(codex),
           "TMPDIR": str(base), "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull}
    subprocess.run(["git", "init", "--quiet"], cwd=product, env=env, check=True, timeout=15,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    local = Path(check_skills.GUIDES) / "local-demo" / "SKILL.md"
    (product / local).parent.mkdir(parents=True)
    files = {Path("AGENTS.md"): b"# Synthetic product\n",
             local: b"---\nname: local-demo\ndescription: Review a synthetic product.\n---\nLocal guide.\n"}
    for path, body in files.items():
        (product / path).write_bytes(body)
    if package is not None:
        product, expected = install_package(base, product, env, package, sha256, rev)
        root = product
    else:
        if __package__:
            from . import skill_distribution
        else:
            import skill_distribution
        expected = skill_distribution.run("pin", checkout, product, rev)
        for action in ("prepare", "check"):
            if not expected or skill_distribution.run(action, checkout, product, rev) != expected:
                raise ValueError("skill selection changed")
        root = checkout.resolve()
    verify(discover(cli, product, env), root, expected, product / local)
    if any((product / path).is_symlink() or (product / path).read_bytes() != body for path, body in files.items()):
        raise ValueError("product input changed")
    return len(expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--checkout", type=Path)
    source.add_argument("--package", type=Path)
    parser.add_argument("--sha256")
    parser.add_argument("--rev", required=True)
    args = parser.parse_args()
    if (args.package is None) != (args.sha256 is None):
        parser.error("--package and --sha256 must be supplied together")
    cli = shutil.which("codex")
    if sys.platform != "darwin" or not cli or not Path("/usr/bin/sandbox-exec").is_file():
        sys.exit("Host probe requires macOS, sandbox-exec and Codex CLI.")
    try:
        with tempfile.TemporaryDirectory(prefix="mf-skill-host-") as tmp:
            count = probe(str(Path(cli).resolve()), Path(tmp).resolve(), args.checkout, args.rev,
                          package=args.package, sha256=args.sha256)
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
        sys.exit("Codex discovery failed. Check the pinned source, sandbox and CLI protocol.")
    print(f"Verified {count} framework skills, their references and one local skill via Codex offline.")


if __name__ == "__main__":
    main()
