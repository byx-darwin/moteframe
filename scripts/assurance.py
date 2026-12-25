"""Check reviewed Cargo boundaries, external API consumers and CI execution evidence."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PORTABLE = {"moteframe-" + name for name in ("assets", "ble", "core", "display", "i2c", "input", "storage", "ui")}
RANK = {"crates": 0, "chips": 1, "boards": 2}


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
        if any("freertos" in f.lower().replace("-", "").replace("_", "") for f in declared):
            raise ValueError("runtime selection belongs in firmware")
        for dep in pkg["dependencies"]:
            if dep["kind"] == "dev":
                continue
            name = dep["name"]
            if "freertos" in name.lower() or any("freertos" in flag.lower() for flag in dep["features"]):
                raise ValueError("runtime dependency belongs in firmware")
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


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--offline", "--locked"], cwd=ROOT,
                                   text=True, timeout=180)


def contracts():
    if __package__:
        from .delivery import policy_map
    else:
        from delivery import policy_map
    policy_map((path, path.read_text()) for path in (ROOT / "docs/standards").glob("*.md"))
    meta = ("metadata", "--format-version", "1", "--no-deps", "--all-features")
    defaults(json.loads(cargo(*meta))["packages"])
    count = device_graph(json.loads(cargo(*meta, "--manifest-path", "devices/Cargo.toml"))["packages"])
    artifacts = cargo("build", "--lib", "--workspace", "--message-format=json")
    if count != 16:
        raise ValueError("review device workspace membership")
    if __package__:
        from .cargo_artifacts import library_flags, target_libraries
    else:
        from cargo_artifacts import library_flags, target_libraries
    libs = target_libraries(artifacts, "debug")
    flags = library_flags(libs)
    names = PORTABLE.intersection(name.replace("_", "-") for name in libs)
    if len(names) != len(PORTABLE):
        raise ValueError("missing portable API")
    with tempfile.TemporaryDirectory(prefix="mf-api-") as directory:
        exe = Path(directory) / "consumer"
        subprocess.run(["rustc", "--edition=2024", "-Dwarnings", "scripts/probes/consumer.rs",
                        *flags, "-o", exe], cwd=ROOT, check=True, timeout=90)
        subprocess.run([exe], check=True, timeout=10)
    print(f"Checked {count} device members and {len(names)} portable crates with an external consumer")


# Ordered, independent expectations. Each key names a step and the receipts it must emit.
JOBS = {
    "offline-regression": {
        "portable": ("make skills check build sdk-switch", ("contracts", "native")),
        "sanitize": ("make sdk-sanitize power-replay", ("sanitize", "joint")),
        "setup": ("cargo +nightly-2026-05-12 miri setup", ()),
        "miri": ("make callback-miri", ("miri",)),
        "policy": ("make supply-chain", ("audit",)),
    },
    "device-regression": {
        "signed": ("scripts/profile_budget.py signed ", ("signed",)),
        "summaries": ("make peripheral-summary ", ("product", "mh", "services")),
        "psram": ("scripts/profile_budget.py dp ", ("dp",)),
        "digest": ("scripts/profile_budget.py digest ", ("digest",)),
        "guides": ("make guide-tests", ("guides",)),
    },
    "mac-probe-regression": {"swift": ("swift -D BLE_CONNECT_TESTS ", ())},
}


def commands(key, primary):
    if key in ("signed", "psram", "digest"):
        group, variable = {"signed": ("signed", "lab"), "psram": ("dp", "dp_images"),
                           "digest": ("digest", "images")}[key]
        return [f'"$RUNNER_TEMP/fr80-model/bin/python" -B ../../../scripts/profile_budget.py {group} '
                f'"${variable}" >> "$GITHUB_STEP_SUMMARY"']
    return {
        "summaries": ['make external-product PYTHON="$model"',
                      'make peripheral-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"',
                      'make firmware-summary PYTHON="$model" >> "$GITHUB_STEP_SUMMARY"'],
        "swift": ["swift -D BLE_CONNECT_TESTS devices/scripts/ble_connect.swift"],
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


def receipts(job, args):
    expected = [f"{key}={value}" for key, _, value in fields(job)]
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
            print(f"### {job} execution", file=stream)
            for item in expected:
                print("- " + item.split("=")[0], "passed" if args.count(item) == 1 else "missing or failed",
                      file=stream)
    if expected != args:
        raise ValueError("missing, skipped or failed CI evidence")


def workflow(source):
    """Check the repository's locked block-style workflow, not arbitrary YAML."""
    chunks = re.split(r"(?m)^  ([a-z-]+):\n", source.split("\njobs:\n", 1)[-1])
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
            if ids:
                key, = ids
                if key not in JOBS[job]:
                    raise ValueError("unknown gate")
                command = JOBS[job][key][0]
                lines = [line.removeprefix("        run: ").removeprefix("          ")
                         for line in step.splitlines() if line.startswith(("        run: ", "          "))]
                last = -1
                for required in commands(key, command):
                    if lines.count(required) != 1 or lines.index(required) <= last:
                        raise ValueError("missing or reordered gate command")
                    last = lines.index(required)
                seen.append(key)
        if seen != list(JOBS[job]):
            raise ValueError("missing, reordered or duplicate gate")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        workflow((ROOT / ".github/workflows/check.yml").read_text())
        contracts()
        receipt("contracts")
    elif sys.argv[1:] == ["audit-passed"]:
        receipt("audit")
    elif sys.argv[1] == "receipts":
        job = sys.argv[2]
        receipts(job, [key + "=" + os.environ.get(variable(key), "") for key, _, _ in fields(job)])
    else:
        raise SystemExit("unexpected assurance arguments")
