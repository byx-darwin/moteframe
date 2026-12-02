"""Library search paths for direct rustc consumers of a Cargo cross-build."""
import json
from pathlib import Path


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
