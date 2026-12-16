"""Library search paths for direct rustc consumers of a Cargo cross-build."""
import json
import os
from pathlib import Path


# The lean check supplies a per-run directory under the repository target.
ROOT = Path(__file__).resolve().parents[1]
CHECK_OUTPUT = ROOT / "target"
if os.environ.get("MOTEFRAME_CHECK_DIR"):
    CHECK_OUTPUT = ROOT / os.environ["MOTEFRAME_CHECK_DIR"]
    if (CHECK_OUTPUT.parent != ROOT / "target" or not CHECK_OUTPUT.name.startswith("lean.")
            or CHECK_OUTPUT.resolve() != CHECK_OUTPUT or not CHECK_OUTPUT.is_dir()):
        raise ValueError("Expected a private lean check directory under target")


def host_environment(target=None):
    """Apply lean settings to host jobs without changing fixed resource probes."""
    env = os.environ.copy()
    if target is not None:
        env["CARGO_TARGET_DIR"] = str(target)
    if CHECK_OUTPUT != ROOT / "target":
        env.update(CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="1", CARGO_PROFILE_TEST_DEBUG="1")
    return env


def target_libraries(messages, target):
    libraries = {}
    for line in messages.splitlines():
        item = json.loads(line)
        if item.get('reason') != 'compiler-artifact':
            continue
        for filename in item['filenames']:
            path = Path(filename)
            if path.suffix == '.rlib' and target in path.parts:
                libraries[item['target']['name']] = filename
    return libraries


def library_flags(libraries):
    # Cargo reports both uplifted libraries and the exact transitive artifacts.
    # The latter live in distinct per-unit directories with Cargo 1.100.
    flags = []
    for directory in sorted({Path(path).parent for path in libraries.values()}):
        flags += ['-L', 'dependency=' + str(directory)]
    for name, path in libraries.items():
        flags += ['--extern', name + '=' + path]
    return flags
