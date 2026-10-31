"""Package one diagnostic Heap member; no default or GC recovery change."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module
prepare = load('gc_root_prepare', HERE/'prepare.py')
sys.path.insert(0, str(ROOT/'toolchains/cxx/native-capacity'))
capacity = load('gc_root_capacity', ROOT/'toolchains/cxx/native-capacity/package.py')
sha, record = prepare.sha, prepare.record


def delta(before, after, replacement, member='Heap.cpp.o'):
    if [r['name'] for r in before] != [r['name'] for r in after]:
        raise ValueError('archive names/order changed')
    if sum(r['name'] == member for r in before) != 1:
        raise ValueError('unique Heap member required')
    if [a['name'] for a, b in zip(before, after) if a != b] != [member]:
        raise ValueError('only Heap may change')
    if next(r['sha256'] for r in after if r['name'] == member) != replacement:
        raise ValueError('replacement bytes differ')


def package(parent, compiled, sdk, output, identity):
    if output.exists() or not re.fullmatch(r'[A-Za-z0-9_-]+', identity):
        raise ValueError('new output and simple identity required')
    if any(output.is_relative_to(p) for p in (parent, compiled, sdk)):
        raise ValueError('output must remain separate from all inputs')
    if sha(parent/'descriptor.json') != prepare.PARENT or sha(parent/'liblagom-gc.a') != prepare.ARCHIVE:
        raise ValueError('pinned combined parent required')
    descriptor = json.loads((parent/'descriptor.json').read_text())
    rows = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    if any(p.is_symlink() for p in parent.rglob('*')):
        raise ValueError('self-contained parent required')
    for row in rows:
        if Path(row['name']).name != row['name'] or sha(parent/row['name']) != row['sha256']:
            raise ValueError('parent input changed')
    proof = json.loads((compiled/'provenance.json').read_text())
    for key, value in [('source', prepare.SOURCE), ('predecessor', prepare.MEMBER), ('parent', prepare.PARENT),
                       ('archive', prepare.ARCHIVE), ('compiler', prepare.COMPILER), ('database', prepare.DATABASE),
                       ('recipe', sha(HERE/'prepare.py')), ('diagnostic_only', True), ('gc_algorithm_changed', False)]:
        if proof.get(key) != value: raise ValueError('diagnostic provenance differs: '+key)
    if sha(compiled/'base-rebuilt.o') != prepare.MEMBER or sha(compiled/'Heap.cpp.o') != proof['object']:
        raise ValueError('predecessor or diagnostic object differs')
    if sha(compiled/'original.cpp') != prepare.SOURCE or sha(compiled/'Heap.cpp') != proof['patched']:
        raise ValueError('compiled source differs')
    if (compiled/'Heap.cpp').read_text() != prepare.transform((compiled/'original.cpp').read_text()):
        raise ValueError('exact logging-only transformation required')
    original = json.loads((compiled/'original-command.json').read_text())
    args = json.loads((compiled/'command.json').read_text())
    for flag in ('-c', '-o'):
        if original.count(flag) != 1 or args.count(flag) != 1: raise ValueError('one source/output required')
        original[original.index(flag)+1] = args[args.index(flag)+1]
    if original != args or sha(sdk/'host/usr/lib/llvm-19/bin/clang++') != prepare.COMPILER:
        raise ValueError('existing compiler and flags required')
    output.mkdir(parents=True)
    for row in rows: shutil.copyfile(parent/row['name'], output/row['name'])
    before = capacity.archive_members(output/'liblagom-gc.a')
    command = [str(sdk/'host/usr/lib/llvm-19/bin/llvm-ar'), 'rDs', str(output/'liblagom-gc.a'), str(compiled/'Heap.cpp.o')]
    subprocess.run(command, env=dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu')), check=True)
    after = capacity.archive_members(output/'liblagom-gc.a')
    delta(before, after, proof['object'])
    for row in descriptor['archives'] + [descriptor['bridge'], descriptor['resources']]:
        if row['name'] != 'liblagom-gc.a' and sha(output/row['name']) != row['sha256']:
            raise ValueError('unrelated runtime input changed')
    shutil.copyfile(parent/'descriptor.json', output/'gc-parent-descriptor.json')
    manifest = json.loads((output/'archive-manifest.json').read_text())
    manifest['directory'] = str(output)
    for row in manifest['archives']: row.update(source=str(output/row['name']), sha256=sha(output/row['name']))
    record(output/'archive-manifest.json', manifest)
    audit = json.loads((output/'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False)
    audit['provenance']['manifest_sha256'] = sha(output/'archive-manifest.json')
    audit['uncovered'].append(dict(reason='Logging-only GC root diagnostic; no fix or stability acceptance.'))
    record(output/'audit-summary.json', audit)
    record(output/'gc-diagnostic.json', dict(compiled=proof, before=before, after=after, command=command,
        llvm_ar_sha256=sha(sdk/'host/usr/lib/llvm-19/bin/llvm-ar'), packager_sha256=sha(__file__), diagnostic_only=True))
    def row(name): return dict(name=name, sha256=sha(output/name), bytes=(output/name).stat().st_size)
    descriptor.update(id=identity, os_only=False, diagnostic_profile=True, accepted=False, packager_sha256=sha(__file__))
    descriptor['archives'] = [row(r['name']) for r in descriptor['archives']]
    names = [r['name'] for r in descriptor['evidence']] + ['gc-parent-descriptor.json', 'gc-diagnostic.json']
    descriptor['evidence'] = [row(name) for name in names]
    record(output/'descriptor.json', descriptor)
    for path in output.iterdir(): path.chmod(0o444)
    output.chmod(0o555)
    print(identity+'@'+sha(output/'descriptor.json'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('parent', 'compiled', 'sdk', 'output'): parser.add_argument(name, type=Path)
    parser.add_argument('identity')
    args = parser.parse_args()
    package(args.parent.resolve(strict=True), args.compiled.resolve(strict=True), args.sdk.resolve(strict=True), args.output.resolve(), args.identity)
