"""Compose initialized JS callers with the original, uninstrumented collector.

This is an explicit candidate, never a default or acceptance update. Both input
descriptors are pinned; the only runtime delta from the presentation parent is
the four already compiled JS caller occurrences.
"""
import argparse
import importlib.util
import json
from pathlib import Path
import re
import shutil

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('runtime_context_package', HERE/'package_context.py')
context = importlib.util.module_from_spec(spec)
spec.loader.exec_module(context)
base = context.base
INITIALIZED = '34751c30df684e7f4ed4b6b982adc5c53180195f2bf0407f1d42d7e488dbd0ae'


def authenticated(directory, expected):
    if any(path.is_symlink() for path in directory.rglob('*')):
        raise ValueError('regular self-contained input required')
    if base.sha(directory/'descriptor.json') != expected:
        raise ValueError('input descriptor changed')
    descriptor = json.loads((directory/'descriptor.json').read_text())
    rows = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    names = [row['name'] for row in rows]
    if len(set(names)) != len(names):
        raise ValueError('duplicate input name')
    for row in rows:
        if Path(row['name']).name != row['name'] or base.sha(directory/row['name']) != row['sha256']:
            raise ValueError('input payload changed')
    return descriptor, rows


def caller_delta(before, after, proof):
    if [row['name'] for row in before] != [row['name'] for row in after]:
        raise ValueError('archive inventory/order changed')
    replacements = {}
    objects = proof['objects']
    if {row['source']: row['source_sha256'] for row in objects} != context.context.SOURCES:
        raise ValueError('complete exact caller set required')
    for row in objects:
        index = row['index']
        if not 0 <= index < len(before) or index in replacements:
            raise ValueError('unique caller occurrence required')
        if before[index]['name'] != row['member'] or before[index]['sha256'] != row['predecessor']:
            raise ValueError('caller predecessor changed')
        if after[index]['sha256'] != row['object']:
            raise ValueError('initialized caller changed')
        replacements[index] = row['predecessor'], after[index]['body']
    context.validate_delta(before, after, replacements)


def package(parent, initialized, output, identity):
    if output.exists() or not re.fullmatch(r'[A-Za-z0-9_-]+', identity):
        raise ValueError('fresh output/simple identity required')
    if any(output.is_relative_to(path) for path in (parent, initialized)):
        raise ValueError('separate output required')
    descriptor, rows = authenticated(parent, base.PARENT)
    fixed, _ = authenticated(initialized, INITIALIZED)
    original_runtime = descriptor['archives'] + [descriptor['bridge'], descriptor['resources']]
    fixed_runtime = fixed['archives'] + [fixed['bridge'], fixed['resources']]
    if [r['name'] for r in original_runtime] != [r['name'] for r in fixed_runtime]:
        raise ValueError('runtime inventory/order changed')
    changed = {a['name'] for a, b in zip(original_runtime, fixed_runtime) if a['sha256'] != b['sha256']}
    if changed != {'liblagom-gc.a', 'liblagom-js.a'}:
        raise ValueError('unexpected initialized diagnostic runtime delta')
    if base.sha(parent/'liblagom-gc.a') != base.ARCHIVE:
        raise ValueError('original uninstrumented collector required')
    proof = json.loads((initialized/'context-initialization.json').read_text())['proof']
    caller_delta(context.context.members(parent/'liblagom-js.a'),
                 context.context.members(initialized/'liblagom-js.a'), proof)
    output.mkdir(parents=True)
    for row in rows:
        shutil.copyfile(parent/row['name'], output/row['name'])
    shutil.copyfile(initialized/'liblagom-js.a', output/'liblagom-js.a')
    shutil.copyfile(parent/'descriptor.json', output/'runtime-parent-descriptor.json')
    shutil.copyfile(initialized/'descriptor.json', output/'initialized-parent-descriptor.json')
    for name in ('context-original.h', 'context-initialized.h', 'context-initialization.json'):
        shutil.copyfile(initialized/name, output/name)
    evidence = dict(parent=base.PARENT, initialized=INITIALIZED,
        collector=base.sha(output/'liblagom-gc.a'), collector_instrumented=False,
        changed_runtime_inputs=['liblagom-js.a'], caller_objects=proof['objects'],
        recipe_sha256=base.sha(__file__), default_changed=False,
        qualification='Composition verified; this uninstrumented candidate still needs guest qualification.')
    base.record(output/'runtime-composition.json', evidence)
    manifest = json.loads((output/'archive-manifest.json').read_text())
    manifest['directory'] = str(output)
    for row in manifest['archives']:
        row.update(source=str(output/row['name']), sha256=base.sha(output/row['name']))
    base.record(output/'archive-manifest.json', manifest)
    derivative = json.loads((output/'os-derivative.json').read_text())
    derivative.update(os_only=False, ladybird_archives_unchanged=False, accepted=False,
                      constant_slots_initialized=True, collector_instrumented=False)
    base.record(output/'os-derivative.json', derivative)
    audit = json.loads((output/'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False)
    audit['provenance']['manifest_sha256'] = base.sha(output/'archive-manifest.json')
    audit['uncovered'].append(dict(reason=evidence['qualification']))
    base.record(output/'audit-summary.json', audit)
    def row(name):
        return dict(name=name, sha256=base.sha(output/name), bytes=(output/name).stat().st_size)
    descriptor.update(id=identity, os_only=False, diagnostic_profile=False, accepted=False,
                      packager_sha256=base.sha(__file__))
    descriptor['archives'] = [row(item['name']) for item in descriptor['archives']]
    names = [item['name'] for item in descriptor['evidence']] + [
        'runtime-parent-descriptor.json', 'initialized-parent-descriptor.json',
        'context-original.h', 'context-initialized.h', 'context-initialization.json', 'runtime-composition.json']
    descriptor['evidence'] = [row(name) for name in names]
    for item in original_runtime:
        expected = base.sha(initialized/item['name']) if item['name'] == 'liblagom-js.a' else item['sha256']
        if base.sha(output/item['name']) != expected:
            raise ValueError('unrelated runtime output changed')
    base.record(output/'descriptor.json', descriptor)
    for path in output.iterdir():
        path.chmod(0o444)
    output.chmod(0o555)
    print(identity+'@'+base.sha(output/'descriptor.json'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('parent', 'initialized', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('identity')
    args = parser.parse_args()
    package(args.parent.resolve(strict=True), args.initialized.resolve(strict=True), args.output.resolve(), args.identity)
