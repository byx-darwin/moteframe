#!/usr/bin/env python3
"""Check the reviewed embedded guides offline. Never run commands from Markdown."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import subprocess
import sys

if __package__:
    from . import guide_cases
    from .check_boundary import ROOT_FILES, SCRIPTS, allowed_device_source
else:
    import guide_cases
    from check_boundary import ROOT_FILES, SCRIPTS, allowed_device_source

GUIDES = ".agents/skills"
PLAN = "docs/plans/2026-12-08-embedded-rust-skills.md"
LOCK = "embedded-skills.lock.json"
REFERENCE = {
    "repository": "https://github.com/MCAI-Labs/embedded-skills",
    "revision": "6e0a961dd246687a889caa9a1dc42374cf5630bf",
    "license": "Apache-2.0",
    "references": {
        "embedded-architecture": "skills/common/embedded-architecture/SKILL.md",
        "embedded-module-manager": "skills/common/embedded-module-manager/SKILL.md",
        "embedded-port-contract": "skills/common/embedded-port-contract/SKILL.md",
        "embedded-sdk-adapter": "skills/common/embedded-sdk-adapter/SKILL.md",
        "embedded-no-std": "skills/rust/embedded-rust-runtime/SKILL.md",
    },
}
MANIFESTS = (
    "Cargo.toml", "devices/Cargo.toml", "examples/ui-low-memory/Cargo.toml",
    "devices/firmware/fr8026d-bringup/Cargo.toml",
    "devices/firmware/fr8029d-bringup/Cargo.toml",
)


def local(root, start, ref):
    """Resolve each step without following links or leaving the checkout."""
    ref = str(ref)
    if Path(ref).is_absolute() or ":" in ref or "\\" in ref:
        raise ValueError("expected a repository-relative path")
    path = start
    for part in Path(ref).parts:
        if not path.is_dir():
            raise ValueError(f"not a directory: {path.relative_to(root)}")
        if part == "..":
            if path == root:
                raise ValueError("path escapes checkout")
            path = path.parent
        else:
            if part.casefold() in (".git", ".worktree", "target") or part not in {p.name for p in path.iterdir()}:
                raise ValueError(f"missing or unsafe reference: {(path / part).relative_to(root)}")
            path = path / part
            if path.is_symlink():
                raise ValueError(f"missing or unsafe reference: {path.relative_to(root)}")
    return path


def read(root, ref):
    path = local(root, root, ref)
    if not path.is_file():
        raise ValueError(f"expected regular file: {path.relative_to(root)}")
    return path.read_text(encoding="utf-8")


# Preserve token boundaries when hiding Markdown. Otherwise a broken link
# such as [label]<!--...-->(path) becomes a valid link during validation.
MASK = "\ufffc"
INLINE = re.compile(r"<!--|(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)")


def markdown(text, *, keep_code=False):
    """Yield visible lines and fenced examples in the repository's Markdown subset."""
    fence = None
    comment = False
    for line in text.splitlines():
        if fence:
            if re.fullmatch(r" {0,3}" + fence[0] + r"{" + str(len(fence)) + r",}[ \t]*", line):
                yield language, "\n".join(block)
                fence = None
            else:
                block.append(line)
            continue
        opener = re.match(r"^ {0,3}(`{3,}|~{3,})(.*)$", line)
        if opener and not comment:
            fence, language = opener.groups()
            language = language.strip()
            block = []
            continue

        # Treat inline code as opaque, including comment delimiters inside it.
        visible = []
        while line:
            if comment:
                _, end, line = line.partition("-->")
                comment = not end
            else:
                token = INLINE.search(line)
                if not token:
                    visible.append(line)
                    break
                visible.append(line[:token.start()])
                comment = token[0] == "<!--"
                visible.append(token[0] if keep_code and not comment else MASK)
                line = line[token.end():]
        yield None, "".join(visible)
    if fence or comment:
        raise ValueError("unclosed Markdown fence or HTML comment")


def prose(text):
    lines = [line if kind is None else "" for kind, line in markdown(text)]
    text = "\n".join(lines)
    if re.search(r"\]\[|^ *\[[^\]\n]+\]:", text, re.M):
        raise ValueError("use inline Markdown links in the guide index")
    return text


def entries(folder):
    return {p.name for p in folder.iterdir()
            if p.name != ".DS_Store" or p.is_symlink() or not p.is_file()}


def check_links(root, source, text):
    text = prose(text)
    origin = source.relative_to(root)
    for ref in re.findall(r"\]\(([^)]*)\)", text):
        if MASK in ref:
            raise ValueError(f"{origin}: markup inside link destination")
        if ref.startswith("https://"):
            continue
        filename, sep, fragment = ref.partition("#")
        target = local(root, source.parent, filename) if filename else source
        if not ref or (filename.endswith("/") and not target.is_dir()):
            raise ValueError(f"{origin}: invalid link")
        if sep:
            body = read(root, target.relative_to(root))
            headings = (line.lstrip("#").strip() for kind, line in markdown(body, keep_code=True)
                        if kind is None and re.match(r"^#{1,6} ", line))
            anchors = {re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-") for h in headings}
            anchors.update(re.findall(r'^<a id="([a-z0-9-]+)"></a>$', prose(body), re.M))
            if fragment not in anchors:
                raise ValueError(f"{origin}: missing heading in {target.relative_to(root)}")
    return text


def guide_index(root, source, approved):
    """Read one complete table and preserve its task-to-guide bindings."""
    text = read(root, source)
    lines = check_links(root, root / source, text).splitlines()
    plan = source == PLAN
    header = "| Skill 与触发示例 | 适用层、输入与操作 | 关键失败场景与验收 |" if plan else "| Task | Guide | Required checks |"
    width = 3
    prefix = "../../" if plan else ""
    if lines.count(header) != 1:
        raise ValueError(f"{source}: expected one visible guide table")
    start = lines.index(header) + 1
    if start >= len(lines) or not re.fullmatch(r"\|" + r"(?: *:?-{3,}:? *\|)" * width, lines[start]):
        raise ValueError(f"{source}: invalid table separator")
    routes = {}
    for line in lines[start + 1:]:
        if not line.startswith("|"):
            break
        cells = [cell.strip() for cell in line[1:-1].split("|")]
        if not line.endswith("|") or len(cells) != width or not all(cells):
            raise ValueError(f"{source}: incomplete guide row")
        if MASK in (cells[0] if plan else line):
            raise ValueError(f"{source}: use plain text and an inline link in each guide entry")
        link = cells[0] if plan else cells[1]
        match = re.fullmatch(r"\[([^]]+)\]\(" + re.escape(prefix + GUIDES) +
                             r"/([^/]+)/SKILL\.md\)(?:「([^」]+)」)?", link)
        if not match:
            raise ValueError(f"{source}: malformed guide link")
        label, name, example = match.groups()
        if name not in approved or name in routes:
            raise ValueError(f"{source}: unknown or duplicate guide")
        if plan:
            if label != name or not example:
                raise ValueError(f"{source}: mismatched guide name or missing example for {name}")
            routes[name] = example
        else:
            if example or not label.strip():
                raise ValueError(f"{source}: invalid guide label for {name}")
            routes[name] = {"task": cells[0], "label": label, "checks": cells[2]}
    if routes.keys() != approved:
        raise ValueError(f"{source}: must link each approved guide exactly once")
    return routes


def inventory(root, approved):
    base = local(root, root, GUIDES)
    actual = entries(base)
    if not approved or actual != approved:
        raise ValueError(f"guide allowlist mismatch: {sorted(actual ^ approved)}")
    routes = guide_index(root, "AGENTS.md", approved)
    hashes = {}
    for name in sorted(approved):
        folder = local(root, base, name)
        if not folder.is_dir() or entries(folder) != {"SKILL.md"}:
            raise ValueError(f"expected only SKILL.md under {folder.relative_to(root)}")
        path = folder / "SKILL.md"
        text = read(root, path.relative_to(root))
        header = re.match(r"---\nname: (embedded-[a-z0-9-]+)\ndescription: ([^\n]+)\n---\n\n# \S", text)
        if not header or header[1] != name:
            raise ValueError(f"{path.relative_to(root)}: invalid name, metadata or title")
        description = header[2]
        if (not re.fullmatch(r"[A-Za-z][^<>\n]{9,1023}", description)
                or ": " in description or " #" in description):
            raise ValueError(f"{path.relative_to(root)}: expected one plain description")
        check_links(root, path, text)
        hashes[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    return hashes, routes


def metadata(root):
    result = {}
    for manifest in MANIFESTS:
        local(root, root, manifest)
        try:
            output = subprocess.run(
                ["cargo", "metadata", "--no-deps", "--frozen", "--format-version=1",
                 "--manifest-path", manifest], cwd=root, check=True, stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            result[manifest] = {p["name"]: p for p in json.loads(output.stdout)["packages"]}
        except (OSError, subprocess.CalledProcessError, KeyError, TypeError, ValueError):
            raise ValueError(f"cannot read offline Cargo metadata for {manifest}") from None
    return result


def cargo_example(root, argv, directory, packages):
    # Arguments after the first separator belong to the runner (e.g. libtest).
    if "--" in argv:
        argv = argv[:argv.index("--")]

    def values(*flags):
        for i, word in enumerate(argv):
            key, eq, value = word.partition("=")
            if word[:2] in flags and len(word) > 2 and word[2] != "=":
                key, eq, value = word[:2], "=", word[2:]
            if key in flags:
                if not eq:
                    value = argv[i + 1] if i + 1 < len(argv) else ""
                if not value or value.startswith("-"):
                    raise ValueError(f"missing argument for {key}")
                yield value

    paths = list(values("--manifest-path")) or ["Cargo.toml"]
    names = list(values("-p", "--package"))
    if len(paths) != 1 or len(names) > 1 or argv[1:2] not in (["test"], ["build"], ["tree"]):
        raise ValueError("unsupported Cargo example")
    manifest = str(directory / paths[0])
    choices = packages.get(manifest, {})
    if not names and len(choices) == 1:
        names = list(choices)
    name = names[0] if names else None
    if name not in choices:
        raise ValueError("unknown manifest or package in Cargo example")
    package = choices[name]
    for triple in values("--target"):
        if triple not in ("thumbv8m.main-none-eabi", "thumbv7m-none-eabi"):
            raise ValueError(f"{name}: unreviewed compilation target")
    edges = package["features"]
    enabled = set(edges) if "--all-features" in argv else set()
    if "--no-default-features" not in argv and "default" in edges:
        enabled.add("default")
    for features in values("--features", "-F"):
        for feature in re.split(r"[,\s]+", features):
            if feature not in package["features"]:
                raise ValueError(f"{name}: unknown feature in Cargo example")
            enabled.add(feature)
    pending = list(enabled)
    while pending:
        for edge in edges[pending.pop()]:
            if edge in edges and edge not in enabled:
                enabled.add(edge)
                pending.append(edge)
    for kind in ("test", "bin"):
        for target in values("--" + kind):
            item = next((t for t in package["targets"] if kind in t["kind"] and t["name"] == target), None)
            if item is None:
                raise ValueError(f"{name}: missing {kind} target")
            required = set(item.get("required-features", []))
            # Cargo metadata omits crate-level gates. Check simple local gates only.
            if kind == "test" and "src_path" in item:
                try:
                    relative = Path(item["src_path"]).relative_to(root)
                except ValueError:
                    raise ValueError(f"{name}: source outside checkout") from None
                source = read(root, relative)
                required.update(re.findall(r'^#!\[cfg\(feature\s*=\s*"([^"]+)"\)\]', source, re.M))
            if required - enabled:
                raise ValueError(f"{name} {target}: missing features required by target")
    if "--lib" in argv and not any("lib" in t["kind"] for t in package["targets"]):
        raise ValueError(f"{name}: missing library")


def commands(root, text, packages):
    """Lint simple direct invocations, not shell flow or variable expansion."""
    for language, block in markdown(text):
        if language != "sh":
            continue
        directory = Path(".")
        for line in block.splitlines():
            argv = shlex.split(line, comments=True)
            if not argv:
                continue
            if argv[0] == "cd":
                directory = local(root, root / directory, argv[1]).relative_to(root)
            elif argv[0] == ")":
                directory = Path(".")
            elif argv[0] == "cargo":
                cargo_example(root, argv, directory, packages)
            elif argv[0] == "make":
                makefile = read(root, directory / "Makefile")
                for goal in argv[1:]:
                    if not re.search(r"^" + re.escape(goal) + ":", makefile, re.M):
                        raise ValueError("missing make target")
            elif argv[0] == "python3":
                if argv[1:5] == ["-B", "-m", "unittest", "discover"]:
                    script = Path(argv[argv.index("-s") + 1]) / argv[argv.index("-p") + 1]
                else:
                    script = Path(argv[2 if argv[1] == "-B" else 1])
                read(root, directory / script)


def verify_lock(root, expected):
    def unique(pairs):
        if len(dict(pairs)) != len(pairs):
            raise ValueError(f"{LOCK}: duplicate key")
        return dict(pairs)
    actual = json.loads(read(root, LOCK), object_pairs_hook=unique)
    if isinstance(actual, dict) and actual.get("routes") != expected.get("routes"):
        raise ValueError(f"{LOCK}: guide routing changed, review task, label and example bindings")
    if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
        raise ValueError(f"{LOCK}: drift detected, review --print-lock before updating")


RESOURCES = (
    "scripts/skill_distribution.py", "scripts/skill_host_probe.py",
    "scripts/skill_package.py", "scripts/skill_export.py", "scripts/tests/test_skill_package.py",
    "scripts/tests/test_skill_distribution.py", "docs/skill-distribution.md",
    "scripts/probes/migration-uart.json", "scripts/probes/migration-pins.json",
    "scripts/probes/migration-exti.json", "scripts/uart_probe.py",
    "scripts/mh1902t_layout.py", "scripts/layout_probe.py", "scripts/ota_probe.py",
    "scripts/sram_probe.py", "scripts/sram_image.py", "scripts/sram_cases.py",
    "scripts/probes/sram/Cargo.lock", "scripts/probes/sram/build.rs", "scripts/probes/sram/sram.x",
    "scripts/probes/sram/diagnostic.rs", "scripts/probes/sram/exercise.rs", "scripts/probes/sram/main.rs",
    "scripts/boot_probe.py", "scripts/probes/boot/boot.lock", "scripts/probes/boot/build.rs",
    "scripts/probes/boot/loader.rs", "scripts/probes/boot/fixture.rs",
    "scripts/probes/boot/nor.rs", "scripts/probes/boot/exercise.rs",
    "scripts/probes/uart-irq/ota.lock", "scripts/probes/uart-irq/ota.rs",
    "scripts/probes/uart-irq/ota_arm.rs", "scripts/probes/uart-irq/ota_host.rs",
    "scripts/probes/uart-irq/ota_port.rs",
    "scripts/probes/uart-irq/layout.lock", "scripts/probes/uart-irq/layout.rs",
    "scripts/probes/uart-irq/peripherals.rs", "scripts/probes/uart-irq/qspi.rs",
    "scripts/probes/uart-irq/nor.rs",
    "scripts/probes/uart-irq/Cargo.lock", "scripts/probes/uart-irq/build.rs", "scripts/probes/uart-irq/main.rs",
    "scripts/probes/migration-tasks.json", "scripts/runtime_probe.py",
    "scripts/probes/freertos-task/Cargo.lock", "scripts/probes/freertos-task/build.rs",
    "scripts/probes/freertos-task/main.rs", "scripts/probes/freertos-task/policy.c",
    "scripts/probes/freertos-task/FreeRTOSConfig.h",
    "scripts/release_linux.py", "scripts/release_link.py", "scripts/release-linux.lock.json",
    "scripts/tests/test_linux_release.py",
    ".github/workflows/check.yml", ".gitleaks.toml", "Makefile", "devices/crates/moteframe-services/src/resources.rs",
    "devices/runtimes/freertos-runtime/Cargo.toml", "devices/runtimes/freertos-runtime/README.md",
    "devices/runtimes/freertos-runtime/src/lib.rs",
    "devices/runtimes/mh1902t-uart-irq/Cargo.toml", "devices/runtimes/mh1902t-uart-irq/README.md",
    "devices/runtimes/mh1902t-uart-irq/src/lib.rs",
    "devices/runtimes/freertos/Cargo.toml", "devices/runtimes/freertos/README.md",
    "devices/runtimes/freertos/src/lib.rs", "devices/runtimes/freertos/src/verify.rs",
    "devices/runtimes/freertos/moteframe_freertos.h", "devices/runtimes/freertos/verify.rs",
    "devices/firmware/mh1902t-bringup/Cargo.toml", "devices/firmware/mh1902t-bringup/Cargo.lock",
    "devices/firmware/mh1902t-bringup/build.rs", "devices/firmware/mh1902t-bringup/check.py",
    "devices/firmware/mh1902t-bringup/check_faults.py",
    "devices/scripts/ble_ota.swift",
    "devices/firmware/fr8026d-bringup/build.rs", "devices/firmware/fr8029d-bringup/build.rs",
    "devices/firmware/fr8029dp-bringup/build.rs", "devices/firmware/fr8029dp-bringup/tools/check_gatt_client_stack.py",
    "devices/firmware/fr8026d-bringup/check_profiles.sh", "devices/firmware/fr8026d-bringup/check_maintenance.sh",
    "devices/firmware/fr8029d-bringup/tools/gatt_notify_memory.py",
    "devices/firmware/fr8029d-bringup/tools/pack_probe.py",
    "scripts/tests/test_skills.py", "scripts/tests/test_contract_review.py",
    "scripts/tests/test_build_cache.py", "scripts/tests/test_secrets.py",
    "scripts/arm_image.py", "scripts/python_cases.py", "scripts/tests/test_maintenance.py",
    "scripts/ci_cases.py", "scripts/doctor.py", "scripts/ci_details.py", "scripts/profile_replay.py",
    "scripts/budget_compare.py", "scripts/cargo_changes.py", "scripts/tests/test_verification.py",
    "scripts/device_profiles.py", "scripts/profile_checks.py", "scripts/acceptance_report.py", "scripts/tests/test_profiles.py", "scripts/probes/profile-tests.json",
    "scripts/assurance.py", "scripts/device_evidence.py", "scripts/probes/flash-evidence.tcl", "scripts/tests/test_assurance.py",
    "scripts/probes/joint-example.json", "scripts/probes/consumer.rs",
    "scripts/acceptance.py", "scripts/sdk_probe.py", "scripts/tests/test_acceptance.py",
    "scripts/probes/ffi.c", "scripts/probes/ffi.rs", "scripts/probes/power-example.json",
    "scripts/tests/test_agent_gates.py", "scripts/tests/test_boundary.py",
    "scripts/tests/test_portable_modules.py", "scripts/check_portable_modules.py", "scripts/check_boundary.py",
    "scripts/delivery.py", "scripts/profile_budget.py", "scripts/check_skills.py",
    "devices/scripts/hardware_review.py", "devices/scripts/product_spec.py",
    "devices/scripts/bench_workflow.py", "devices/scripts/bench_stage2.py", "devices/scripts/bench_logs.py",
    "scripts/tests/test_bench.py", "scripts/tests/test_hardware_review.py",
    "scripts/tests/test_product_spec.py", "scripts/tests/test_firmware_budget.py",
    "scripts/tests/test_delivery.py",
    "scripts/guide_cases.py", "scripts/check_product.py", "devices/scripts/firmware_budget.py",
    "scripts/contract_review.py", "scripts/probes/sdk-example.json", "scripts/probes/replay-example.json",
    "examples/external-services/Cargo.toml", "examples/external-services/Cargo.lock",
    "examples/external-services/src/main.rs",
    "examples/external-mh1902t/Cargo.toml", "examples/external-mh1902t/Cargo.lock",
    "examples/external-mh1902t/src/lib.rs", "examples/external-mh1902t/build.rs",
    "examples/external-mh1902t/src/standalone.rs", "examples/external-mh1902t/README.md",
    "devices/runtimes/Cargo.toml", "devices/runtimes/Cargo.lock", "devices/runtimes/mh1902t-rt/README.md",
    "devices/runtimes/mh1902t-rt/Cargo.toml", "devices/runtimes/mh1902t-rt/src/lib.rs",
    "devices/runtimes/mh1902t-rt/sections.x", "scripts/probes/migration-runtime.json", "scripts/probes/migration-build.json",
    "scripts/migration_baseline.py", "scripts/tests/test_migration.py", "scripts/probes/migration-baseline.json",
    "devices/firmware/fr8029dp-bringup/tests/product-link/Cargo.toml",
    "devices/firmware/fr8029dp-bringup/tests/product-link/build.rs",
    "devices/firmware/fr8029dp-bringup/tests/product-link/src/main.rs",
)


def resource_hashes(root):
    hashes = {}
    for ref in RESOURCES:
        if ref not in ROOT_FILES | SCRIPTS and not allowed_device_source(ref):
            raise ValueError("unreviewed guide resource")
        path = local(root, root, ref)
        if not path.is_file():
            raise ValueError("expected a regular guide resource")
        hashes[ref] = hashlib.sha256(path.read_bytes()).hexdigest()
    return hashes


def candidate(root, preview=False):
    approved = {Path(p).parent.name for p in ROOT_FILES if p.startswith(GUIDES + "/")}
    hashes, routes = inventory(root, approved)
    examples = guide_index(root, PLAN, approved)
    for name, example in examples.items():
        routes[name]["example"] = example
    if not REFERENCE["references"].keys() <= approved:
        raise ValueError("upstream mapping references an unapproved guide")
    if __package__:
        from .delivery import verify_policies
    else:
        from delivery import verify_policies
    standards = []
    for ref in sorted(ROOT_FILES):
        if ref.startswith("docs/standards/"):
            text = read(root, ref)
            if preview and ref == "docs/standards/README.md" and not (root / LOCK).exists():
                text = text.replace(f"](../../{LOCK})", "]")
            check_links(root, root / ref, text)
            standards.append((root / ref, text))
    verify_policies(standards)
    pin = f"({REFERENCE['repository']}/tree/{REFERENCE['revision']})（{REFERENCE['license']}）"
    if pin not in prose(read(root, "docs/standards/README.md")):
        raise ValueError("standards index has a different upstream revision")
    packages = metadata(root)
    for name in hashes:
        try:
            commands(root, read(root, f"{GUIDES}/{name}/SKILL.md"), packages)
        except (ValueError, IndexError) as error:
            raise ValueError(f"{name}: {error}") from error
    for case in guide_cases.CASES:
        text = read(root, f"{GUIDES}/embedded-{case[0]}/SKILL.md")
        blocks = "\n".join(block for language, block in markdown(text) if language == "sh")
        guide_cases.check_binding(blocks, guide_cases.argv(case))
    pairs = guide_cases.coverage()
    if pairs.keys() != approved:
        raise ValueError("missing guide acceptance pair")
    for guide, tests in pairs.items():
        routes[guide]["tests"] = tests
    return {"version": 5, "upstream": REFERENCE, "sha256": hashes, "routes": routes,
            "resources": resource_hashes(root)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--print-lock", action="store_true", help="preview the lock without writing")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    try:
        expected = candidate(root, args.print_lock)
        if args.print_lock:
            print(json.dumps(expected, ensure_ascii=False, sort_keys=True, indent=2))
        else:
            verify_lock(root, expected)
            print(f"Verified {len(expected['sha256'])} embedded guides offline.")
    except (OSError, subprocess.CalledProcessError, UnicodeError):
        sys.exit("guide check failed: cannot read project input or run offline tools")
    except ValueError as error:
        sys.exit(f"guide check failed: {error}")


if __name__ == "__main__":
    main()
