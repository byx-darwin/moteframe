#!/usr/bin/env python3
"""Measure executed storage/BLE consumers without attributing full-stack costs."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from cargo_artifacts import CHECK_OUTPUT, target_libraries

from check_core_compatibility import (ROOT, TARGET, SEEDS, LINKER, context, fixed_environment,
                                      libraries, options, run)
from check_memory import read_layout, read_object
from check_ui_memory import linked_sections

PROBE = ROOT / 'scripts/probes/portable_modules.rs'
OUT = CHECK_OUTPUT / 'portable-modules-delivery/resources'
MODES = {'storage-owned': 'storage_owned', 'storage-borrowed': 'storage_borrowed',
         'ble8': 'ble8', 'ble32': 'ble32', 'ble-borrowed8': 'ble_borrowed8'}


def validate_evidence(cases):
    if set(cases) != set(MODES):
        raise ValueError('missing portable module consumers')
    for case in cases.values():
        sections = case.get('sections', {})
        values = case.get('host_outputs', [])
        if (set(sections) != {'.text', '.rodata', '.data', '.bss'} or not sections['.text']
                or any(type(n) is not int or n < 0 for n in sections.values())
                or sections['.data'] or sections['.bss']):
            raise ValueError('invalid linked sections or unexpected static mutable storage')
        if (type(case.get('exercise_frame')) is not int or case['exercise_frame'] < 0
                or len(values) != len(SEEDS) or len(set(values)) < 2
                or any(type(n) is not int or not 0 <= n <= 0xffffffff for n in values)
                or not case.get('layout')):
            raise ValueError('missing executed behavior/layout/local-frame evidence')
    for left, right in [('storage-owned', 'storage-borrowed'), ('ble8', 'ble32'), ('ble8', 'ble-borrowed8')]:
        if cases[left]['host_outputs'] != cases[right]['host_outputs']:
            raise ValueError('equivalent consumers differ: ' + left + '/' + right)
    if cases['ble32']['layout']['MODULE_SLOT'] - cases['ble8']['layout']['MODULE_SLOT'] != 24:
        raise ValueError('inline slot layout does not reflect 8/32-byte capacity')


def build(target, folder):
    libs = libraries(ROOT, target, folder)
    settings = {'opt-level': '"s"', 'lto': '"fat"', 'codegen-units': '1', 'panic': '"abort"',
                'debug': '0', 'strip': '"none"', 'debug-assertions': 'false', 'overflow-checks': 'false',
                'incremental': 'false', 'split-debuginfo': '"off"', 'rpath': 'false'}
    config = [arg for key, value in settings.items() for arg in ['--config', f'profile.release.{key}={value}']]
    output = run(['cargo', 'build', '-p', 'moteframe-storage', '-p', 'moteframe-ble', '--lib', '--release',
                  '--target', target, '--target-dir', str(folder), '--offline', '--locked', '--message-format=json', *config])
    libs.update(target_libraries(output, target))
    if not {'moteframe_storage', 'moteframe_ble'} <= set(libs):
        raise ValueError('missing actual new module libraries')
    return libs


def flags(target, libs, mode):
    return options(target, libs, []) + [arg for flag in [*MODES.values(), 'module_layout']
                                      for arg in ['--check-cfg', f'cfg({flag})']] + ['--cfg', MODES[mode]]


def measure(mode, host, host_libs, arm_libs):
    folder = OUT / mode
    folder.mkdir(parents=True, exist_ok=True)
    hflags, aflags = flags(host, host_libs, mode), flags(TARGET, arm_libs, mode)
    library = folder / 'libmodule_probe.rlib'
    run(['rustc', str(PROBE), '--crate-name', 'module_probe', '--crate-type', 'rlib', *hflags, '-o', str(library)])
    host_entry = folder / 'host.rs'
    host_entry.write_text('fn main(){println!("{:?}",' + str(SEEDS) + '.map(|s|module_probe::exercise(core::hint::black_box(s))));}\n')
    exe = folder / 'host'
    run(['rustc', str(host_entry), *hflags, '--extern', 'module_probe=' + str(library), '-Clto=fat', '-o', str(exe)])
    values = json.loads(run([str(exe)]))
    ir, obj = folder / 'probe.ll', folder / 'probe.o'
    run(['rustc', str(PROBE), '--crate-name', 'module_probe', '--crate-type', 'rlib', *aflags,
         '--cfg', 'module_layout', '-Zemit-stack-sizes', '--emit', f'link={library},llvm-ir={ir},obj={obj}'],
        env={**os.environ, 'RUSTC_BOOTSTRAP': '1'})
    names = {'MODULE_OWNER'} | ({'MODULE_SLOT'} if mode.startswith('ble') else set())
    layout = read_layout(ir.read_text(), names)
    frames = read_object(obj.read_bytes())['function_frames']
    entry_frames = [size for symbol, size in frames.items() if symbol.endswith('8exercise')]
    if len(entry_frames) != 1:
        raise ValueError('missing/ambiguous portable consumer frame')
    run(['rustc', str(PROBE), '--crate-name', 'module_probe', '--crate-type', 'rlib', *aflags, '-o', str(library)])
    entry, linker, elf = folder / 'entry.rs', folder / 'link.ld', folder / 'consumer.elf'
    entry.write_text('''#![no_std]
#![no_main]
#[panic_handler] fn panic(_: &core::panic::PanicInfo)->!{loop{core::hint::spin_loop();}}
#[unsafe(no_mangle)] pub extern "C" fn probe_entry()->!{let _=core::hint::black_box(module_probe::exercise(core::hint::black_box(0)));loop{core::hint::spin_loop();}}
''')
    linker.write_text(LINKER)
    run(['rustc', str(entry), *aflags, '--extern', 'module_probe=' + str(library), '-L', 'dependency=' + str(folder),
         '-Clto=fat', '-Clink-arg=-T' + str(linker), '-o', str(elf)])
    return {'host_outputs': values, 'layout': layout, 'exercise_frame': entry_frames[0],
            'sections': linked_sections(elf.read_bytes()), 'local_frames': frames}


def reject_runtime_features(graph):
    if any(f'feature "{name}"' in graph for name in ('alloc', 'std')):
        raise ValueError('portable runtime enabled an alloc/std feature')


def check_runtime_graph():
    """Link every portable library together without a global allocator."""
    common = ['--workspace', '--all-features', '--target', TARGET, '--locked', '--offline']
    graph = run(['cargo', 'tree', *common, '-e', 'normal,features'])
    reject_runtime_features(graph)
    messages = run(['cargo', 'build', *common, '--lib', '--release', '--message-format=json',
                    '--target-dir', str(OUT / 'arm-build')])
    libs = target_libraries(messages, TARGET)
    roots = sorted((ROOT / 'crates').glob('*/src/lib.rs'))
    imports = []
    for root in roots:
        name = root.parents[1].name.replace('-', '_')
        lines = root.read_text().splitlines()
        if name not in libs or '#![no_std]' not in lines or '#![forbid(unsafe_code)]' not in lines:
            raise ValueError(f'missing portable crate or safety attribute: {name}')
        imports.append(f'extern crate {name};')
    if not imports:
        raise ValueError('no portable libraries found')
    # A graph-only link. No firmware entry point, board startup or runtime claims.
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        entry = Path(tmp) / 'graph.rs'
        source = '#![no_std]\n#![no_main]\n#[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }\n'
        source += '\n'.join(imports) + '\n'
        entry.write_text(source)
        args = ['rustc', str(entry), *options(TARGET, libs, []), '-Clto=fat',
                '-Clink-arg=--entry=0', '-o', str(Path(tmp) / 'graph.elf')]
        run(args)
        entry.write_text(source + 'extern crate alloc;\n')
        result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True)
        if not result.returncode or 'no global memory allocator' not in result.stderr:
            raise ValueError('allocator negative control failed: ' + result.stderr)
    print(f'{len(imports)} portable libraries linked without allocator; alloc control rejected')


def main():
    fixed_environment()
    run(['rustfmt', '--edition', '2024', '--check', str(PROBE)])
    host = next(x.removeprefix('host: ') for x in run(['rustc', '-vV']).splitlines() if x.startswith('host: '))
    hlibs, alibs = build(host, OUT / 'host-build'), build(TARGET, OUT / 'arm-build')
    cases = {name: measure(name, host, hlibs, alibs) for name in MODES}
    validate_evidence(cases)
    check_runtime_graph()
    import hashlib
    environment = context()
    environment['probe_sha256'] = hashlib.sha256(PROBE.read_bytes()).hexdigest()
    report = {'environment': environment, 'cases': cases,
              'limits': 'Fixed Cortex-M33 consumers/local frames; excludes physical storage, BLE stack, firmware call-chain/IRQ stack and hardware qualification.'}
    (OUT / 'report.json').write_text(json.dumps(report, indent=2, sort_keys=True) + '\n')
    print('Portable storage/BLE resource evidence: ' + str((OUT / 'report.json').relative_to(ROOT)))


if __name__ == '__main__':
    main()
