"""Package exact caller occurrences without replacing same-named neighbors."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('initialized_context', HERE/'context_initialization.py')
context = importlib.util.module_from_spec(spec)
spec.loader.exec_module(context)
base = context.base
AR = 'facf5c7b3ec9d3d7da68c75901e1bf70a22ce7293263623394caff366d284b59'


def replace_payloads(data, replacements):
    """Keep original member/long-name headers; discard only rebuilt symbol indices.

    Replacement keys are occurrence indices, authenticated by old body hashes.
    The caller rebuilds the symbol index after all payload sizes are final.
    """
    if data[:8] != b'!<arch>\n': raise ValueError('GNU archive required')
    result, offset, occurrence, used = bytearray(data[:8]), 8, 0, set()
    while offset < len(data):
        header = data[offset:offset+60]
        if len(header) != 60 or header[58:] != b'`\n': raise ValueError('archive header')
        size = int(header[48:58].strip())
        begin, end = offset+60, offset+60+size
        if size < 0 or end > len(data): raise ValueError('archive payload')
        body, name = data[begin:end], header[:16].strip()
        if name not in (b'/', b'/SYM64/'):
            if name != b'//':
                if occurrence in replacements:
                    expected, replacement = replacements[occurrence]
                    if hashlib.sha256(body).hexdigest() != expected: raise ValueError('predecessor occurrence changed')
                    body = replacement
                    header = header[:48] + str(len(body)).encode().ljust(10) + header[58:]
                    used.add(occurrence)
                occurrence += 1
            result += header + body + (b'\n' if len(body) & 1 else b'')
        offset = end + (size & 1)
    if offset != len(data) or used != set(replacements): raise ValueError('missing exact replacement occurrence')
    return bytes(result)


def validate_delta(before, after, replacements):
    if [row['name'] for row in before] != [row['name'] for row in after]: raise ValueError('archive order changed')
    changed = {index for index, (a, b) in enumerate(zip(before, after)) if a['sha256'] != b['sha256']}
    if changed != set(replacements): raise ValueError('unrelated or missing member delta')
    for index, (_, body) in replacements.items():
        if after[index]['sha256'] != hashlib.sha256(body).hexdigest(): raise ValueError('replacement identity changed')


def package(parent, compiled, sdk, output, identity):
    if output.exists() or not re.fullmatch(r'[A-Za-z0-9_-]+', identity): raise ValueError('fresh output/simple identity required')
    if any(output.is_relative_to(path) for path in (parent, compiled, sdk)): raise ValueError('external output required')
    if base.sha(parent/'descriptor.json') != context.PARENT or base.sha(parent/'liblagom-js.a') != context.ARCHIVE:
        raise ValueError('exact root-diagnostic parent required')
    if any(path.is_symlink() for path in parent.rglob('*')) or any(path.is_symlink() for path in compiled.rglob('*')):
        raise ValueError('regular owned inputs required')
    descriptor = json.loads((parent/'descriptor.json').read_text())
    rows = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    for row in rows:
        if Path(row['name']).name != row['name'] or base.sha(parent/row['name']) != row['sha256']: raise ValueError('parent input changed')
    proof = json.loads((compiled/'provenance.json').read_text())
    expected = dict(header=context.HEADER, parent=context.PARENT, archive=context.ARCHIVE,
        compiler=base.COMPILER, database=base.DATABASE, recipe=base.sha(HERE/'context_initialization.py'))
    if any(proof.get(key) != value for key, value in expected.items()): raise ValueError('context proof changed')
    header = compiled/'include/LibJS/Runtime/ExecutionContext.h'
    if base.sha(compiled/'original.h') != context.HEADER or base.sha(header) != proof['initialized_header']:
        raise ValueError('context header changed')
    if header.read_text() != context.transform((compiled/'original.h').read_text()): raise ValueError('only initialization change permitted')
    before = context.members(parent/'liblagom-js.a')
    database = sdk/'build/aarch64-browser/compile_commands.json'
    if base.sha(database) != base.DATABASE: raise ValueError('actual compile database changed')
    commands = json.loads(database.read_text())
    replacements = {}
    if {row['source']:row['source_sha256'] for row in proof['objects']} != context.SOURCES:
        raise ValueError('complete caller set required')
    for row in proof['objects']:
        run = compiled/Path(row['source']).stem
        if base.sha(run/'base.o') != row['predecessor'] or base.sha(run/row['member']) != row['object']:
            raise ValueError('caller bytes changed')
        index = row['index']
        if not 0 <= index < len(before) or index in replacements or before[index]['name'] != row['member'] or before[index]['sha256'] != row['predecessor']:
            raise ValueError('exact caller occurrence required')
        original = json.loads((run/'original-command.json').read_text())
        source = sdk/'native-source/ladybird'/row['source']
        if base.sha(source) != row['source_sha256']: raise ValueError('actual caller source changed')
        actual = [item for item in commands if item['file'] == str(source)]
        if len(actual) != 1 or context.shlex.split(actual[0]['command']) != original:
            raise ValueError('actual caller command required')
        command = original.copy()
        command.insert(1, '-I'+str(compiled/'include'))
        command[command.index('-o')+1] = str(run/row['member'])
        command += ['-MD', '-MF', str(run/'headers.d'), '-MT', row['member']]
        if command != json.loads((run/'command.json').read_text()): raise ValueError('caller flags changed')
        headers = json.loads((run/'headers.json').read_text())
        if not any(item['path'] == str(header) and item['sha256'] == proof['initialized_header'] for item in headers):
            raise ValueError('actual initialized header dependency required')
        for item in headers:
            if base.sha(Path(item['path'])) != item['sha256']: raise ValueError('header closure changed')
        replacements[index] = row['predecessor'], (run/row['member']).read_bytes()
    ar = sdk/'host/usr/lib/llvm-19/bin/llvm-ar'
    if base.sha(ar) != AR or base.sha(sdk/'host/usr/lib/llvm-19/bin/clang++') != base.COMPILER:
        raise ValueError('actual archive/compiler tools required')
    output.mkdir(parents=True)
    for row in rows: shutil.copyfile(parent/row['name'], output/row['name'])
    archive = output/'liblagom-js.a'
    archive.write_bytes(replace_payloads(archive.read_bytes(), replacements))
    command = [str(ar), 'sD', str(archive)]
    subprocess.run(command, env=dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu')), check=True)
    after = context.members(archive)
    validate_delta(before, after, replacements)
    for row in descriptor['archives'] + [descriptor['bridge'], descriptor['resources']]:
        if row['name'] != 'liblagom-js.a' and base.sha(output/row['name']) != row['sha256']: raise ValueError('unrelated input changed')
    shutil.copyfile(parent/'descriptor.json', output/'context-parent-descriptor.json')
    shutil.copyfile(compiled/'original.h', output/'context-original.h')
    shutil.copyfile(header, output/'context-initialized.h')
    base.record(output/'context-initialization.json', dict(proof=proof, package_recipe=base.sha(__file__),
        symbols_command=command, before=[{k:v for k,v in r.items() if k!='body'} for r in before],
        after=[{k:v for k,v in r.items() if k!='body'} for r in after],
        qualification='constant-slot initialization fix; original fatal cause and guest acceptance remain unqualified'))
    derivative = json.loads((output/'os-derivative.json').read_text())
    derivative.update(os_only=False, ladybird_archives_unchanged=False, accepted=False, constant_slots_initialized=True)
    base.record(output/'os-derivative.json', derivative)
    manifest = json.loads((output/'archive-manifest.json').read_text())
    manifest['directory'] = str(output)
    for row in manifest['archives']: row.update(source=str(output/row['name']), sha256=base.sha(output/row['name']))
    base.record(output/'archive-manifest.json', manifest)
    audit = json.loads((output/'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False)
    audit['provenance']['manifest_sha256'] = base.sha(output/'archive-manifest.json')
    audit['uncovered'].append(dict(reason='Constant-slot initialization has executable regression evidence; original-fatal/guest qualification pending.'))
    base.record(output/'audit-summary.json', audit)
    def row(name): return dict(name=name, sha256=base.sha(output/name), bytes=(output/name).stat().st_size)
    descriptor.update(id=identity, os_only=False, diagnostic_profile=True, accepted=False, packager_sha256=base.sha(__file__))
    descriptor['archives'] = [row(item['name']) for item in descriptor['archives']]
    evidence = [item['name'] for item in descriptor['evidence']] + ['context-parent-descriptor.json', 'context-original.h', 'context-initialized.h', 'context-initialization.json']
    descriptor['evidence'] = [row(name) for name in evidence]
    base.record(output/'descriptor.json', descriptor)
    for path in output.iterdir(): path.chmod(0o444)
    output.chmod(0o555)
    print(identity+'@'+base.sha(output/'descriptor.json'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('parent', 'compiled', 'sdk', 'output'): parser.add_argument(name, type=Path)
    parser.add_argument('identity')
    args = parser.parse_args()
    package(args.parent.resolve(strict=True), args.compiled.resolve(strict=True), args.sdk.resolve(strict=True), args.output.resolve(), args.identity)
