"""Package the two logging-only GC/VM members against the combined parent."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module
vm = load('gc_vm_diagnostic', HERE/'vm_context.py')
pkg = load('gc_vm_package_base', HERE/'package.py')
base = vm.base
sha, record = base.sha, base.record


def package(parent, compiled, sdk, output, identity):
    if output.exists() or not re.fullmatch(r'[A-Za-z0-9_-]+', identity): raise ValueError('fresh output/simple ID required')
    if any(output.is_relative_to(p) for p in (parent, compiled, sdk)): raise ValueError('separate output required')
    if sha(parent/'descriptor.json') != base.PARENT: raise ValueError('exact combined parent required')
    descriptor = json.loads((parent/'descriptor.json').read_text())
    rows = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    if any(p.is_symlink() for p in parent.rglob('*')): raise ValueError('regular parent required')
    for row in rows:
        if Path(row['name']).name != row['name'] or sha(parent/row['name']) != row['sha256']: raise ValueError('parent changed')
    summary = json.loads((compiled/'vm-diagnostic.json').read_text())
    if summary['recipe'] != sha(HERE/'vm_context.py'): raise ValueError('VM diagnostic recipe changed')
    specs = [('heap', 'liblagom-gc.a', 'Heap.cpp.o', base.SOURCE, base.ARCHIVE, base.MEMBER, vm.heap_transform),
             ('vm', 'liblagom-js.a', 'VM.cpp.o', vm.VM_SOURCE, vm.VM_ARCHIVE, vm.VM_MEMBER, vm.vm_transform)]
    proofs = {}
    for name, archive, member, source, old_archive, old_member, transform in specs:
        directory = compiled/name
        proof = json.loads((directory/'provenance.json').read_text())
        expected = dict(source=source, predecessor=old_member, parent=base.PARENT, archive=old_archive,
            compiler=base.COMPILER, database=base.DATABASE, recipe=sha(HERE/'prepare.py'), diagnostic_only=True, gc_algorithm_changed=False)
        if any(proof.get(key) != value for key, value in expected.items()): raise ValueError('compiled proof changed')
        if sha(parent/archive) != old_archive or sha(directory/'base-rebuilt.o') != old_member: raise ValueError('predecessor changed')
        if sha(directory/'original.cpp') != source or sha(directory/member) != proof['object']: raise ValueError('compiled bytes changed')
        patched = directory/member.removesuffix('.o')
        if sha(patched) != proof['patched'] or patched.read_text() != transform((directory/'original.cpp').read_text()): raise ValueError('logging-only transform required')
        original, args = [json.loads((directory/f).read_text()) for f in ('original-command.json', 'command.json')]
        for flag in ('-c', '-o'):
            if original.count(flag) != 1 or args.count(flag) != 1: raise ValueError('one source/output required')
            original[original.index(flag)+1] = args[args.index(flag)+1]
        if original != args: raise ValueError('compile flags changed')
        proofs[name] = proof
    if sha(sdk/'host/usr/lib/llvm-19/bin/clang++') != base.COMPILER: raise ValueError('compiler changed')
    output.mkdir(parents=True)
    for row in rows: shutil.copyfile(parent/row['name'], output/row['name'])
    deltas = {}
    for name, archive, member, *_ in specs:
        before = pkg.capacity.archive_members(output/archive)
        command = [str(sdk/'host/usr/lib/llvm-19/bin/llvm-ar'), 'rDs', str(output/archive), str(compiled/name/member)]
        subprocess.run(command, env=dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu')), check=True)
        after = pkg.capacity.archive_members(output/archive)
        pkg.delta(before, after, proofs[name]['object'], member)
        deltas[archive] = dict(before=before, after=after, command=command)
    for row in descriptor['archives'] + [descriptor['bridge'], descriptor['resources']]:
        if row['name'] not in deltas and sha(output/row['name']) != row['sha256']: raise ValueError('unrelated input changed')
    shutil.copyfile(parent/'descriptor.json', output/'gcvm-parent-descriptor.json')
    shutil.copyfile(parent/'os-derivative.json', output/'gcvm-parent-os-derivative.json')
    derivative = json.loads((output/'os-derivative.json').read_text())
    derivative.update(os_only=False, ladybird_archives_unchanged=False, accepted=False, gc_vm_logging_only=True)
    record(output/'os-derivative.json', derivative)
    manifest = json.loads((output/'archive-manifest.json').read_text())
    manifest['directory'] = str(output)
    for row in manifest['archives']: row.update(source=str(output/row['name']), sha256=sha(output/row['name']))
    record(output/'archive-manifest.json', manifest)
    audit = json.loads((output/'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False)
    audit['provenance']['manifest_sha256'] = sha(output/'archive-manifest.json')
    audit['uncovered'].append(dict(reason='GC/VM root-source logging only; no root filtering, fix or stability acceptance.'))
    record(output/'audit-summary.json', audit)
    record(output/'gc-vm-diagnostic.json', dict(compiled=proofs, archives=deltas, recipe=sha(__file__), diagnostic_only=True))
    def row(name): return dict(name=name, sha256=sha(output/name), bytes=(output/name).stat().st_size)
    descriptor.update(id=identity, os_only=False, diagnostic_profile=True, accepted=False, packager_sha256=sha(__file__))
    descriptor['archives'] = [row(r['name']) for r in descriptor['archives']]
    evidence = [r['name'] for r in descriptor['evidence']] + ['gcvm-parent-descriptor.json', 'gcvm-parent-os-derivative.json', 'gc-vm-diagnostic.json']
    descriptor['evidence'] = [row(name) for name in evidence]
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
