"""Offline occurrence-aware x86 derivative; publication/defaults are separate."""
import argparse
import json
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import input_cache
import re
import shutil
import subprocess
import os
import importlib.util

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('x86_context_prepare', HERE/'prepare.py')
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)
sha, record = prepare.sha, prepare.record
COMMANDS = {
    'Interpreter.cpp': '9482d749b5fbb94a580f7d9898de4a2a3c40c130e35a33b540c6be2eea0de208',
    'SourceTextModule.cpp': 'adce7742b8bf6e866980cab38cfbae7d44e2da4dc0eb5541edd47132500fe70f',
    'AbstractOperations.cpp': 'e52baffa8da204c36dd948e1df960761d595f7cc94cc2686e05dabe6c9dcefd4',
    'ExecutionContext.cpp': '92a8603d2a43ff9a1b16b20c601132dd6af76f068c03d86a63089f8c1857f420',
}


def proof_replacements(compiled, sdk, before, live=True, logical=None):
    logical = compiled if logical is None else logical
    proof = json.loads((compiled/'provenance.json').read_text())
    expected = dict(architecture='x86_64', header=prepare.context.HEADER, parent=prepare.PARENT,
        archive=prepare.ARCHIVE, compiler=prepare.x86.COMPILER, database=prepare.x86.DATABASE,
        llvm_ar=prepare.x86.AR, recipe=sha(HERE/'prepare.py'),
        transform=sha(HERE.parent/'gc-root-diagnostic/context_initialization.py'), accepted=False, guest_acceptance=False)
    if any(proof.get(key) != value for key, value in expected.items()):
        raise ValueError('pinned preparation proof differs')
    header = compiled/'include/LibJS/Runtime/ExecutionContext.h'
    if sha(compiled/'original.h') != prepare.context.HEADER or sha(header) != proof['initialized_header'] or header.read_text() != prepare.context.transform((compiled/'original.h').read_text()):
        raise ValueError('exact header initialization required')
    objects = proof['objects']
    if len(objects) != 4 or {row['source']: row['source_sha256'] for row in objects} != prepare.context.SOURCES:
        raise ValueError('all four actual nonzero-constant callers required')
    commands = json.loads((sdk/'build/x86_64-browser/compile_commands.json').read_text()) if live else None
    replacements = {}
    for row in objects:
        run = compiled/Path(row['source']).stem
        for name, key in ((row['member'], 'object'), ('base.o', 'predecessor'),
                          ('original-command.json', 'original_command_sha256'), ('command.json', 'command_sha256'),
                          ('dependencies.json', 'dependencies_sha256'), ('base-dependencies.json', 'base_dependencies_sha256')):
            if sha(run/name) != row[key]:
                raise ValueError('object/command/dependency evidence changed')
        body = (run/row['member']).read_bytes()
        if body[:6] != b'\x7fELF\x02\x01' or body[16:20] != b'\x01\x00\x3e\x00':
            raise ValueError('x86 relocatable object required')
        index = row['index']
        if not 0 <= index < len(before) or index in replacements or before[index]['name'] != row['member'] or before[index]['sha256'] != row['predecessor']:
            raise ValueError('exact rebuilt predecessor occurrence required')
        if row['original_command_sha256'] != COMMANDS[Path(row['source']).name]:
            raise ValueError('pinned actual x86 predecessor command required')
        original = json.loads((run/'original-command.json').read_text())
        args = original.copy()
        args.insert(1, '-I'+str(logical/'include'))
        args[args.index('-o')+1] = str(logical/Path(row['source']).stem/row['member'])
        if args != json.loads((run/'command.json').read_text()):
            raise ValueError('only output/header overlay may change actual flags')
        deps = json.loads((run/'dependencies.json').read_text())
        old_deps = json.loads((run/'base-dependencies.json').read_text())
        original_header = str((sdk/'native-source/ladybird/Libraries/LibJS/Runtime/ExecutionContext.h').resolve())
        logical_header = str(logical/'include/LibJS/Runtime/ExecutionContext.h')
        if len(deps) != row['dependency_count'] or deps.get(logical_header, {}).get('sha256') != proof['initialized_header'] or original_header in deps or old_deps.get(original_header, {}).get('sha256') != prepare.context.HEADER:
            raise ValueError('actual context dependencies required')
        if {p:v for p,v in deps.items() if p != logical_header} != {p:v for p,v in old_deps.items() if p != original_header}:
            raise ValueError('unrelated dependency delta')
        if live:
            source = sdk/'native-source/ladybird'/row['source']
            _, actual = prepare.actual_command(commands, source, sdk/'host/usr/lib/llvm-19/bin/clang++')
            if actual != original or sha(source) != row['source_sha256']:
                raise ValueError('actual command/source changed')
            if any(sha(Path(path)) != data['sha256'] for path, data in deps.items()):
                raise ValueError('live header closure changed')
        replacements[index] = row['predecessor'], body
    return proof, replacements


def build(sdk, parent, compiled, output, identity):
    if output.exists() or not re.fullmatch(r'[A-Za-z0-9_-]+', identity) or any(output.is_relative_to(p) for p in (sdk, parent, compiled)):
        raise ValueError('fresh external output/simple identity required')
    prepare.authenticate(sdk, parent)
    before = prepare.context.members(parent/'liblagom-js.a')
    proof, replacements = proof_replacements(compiled, sdk, before)
    base = json.loads((parent/'descriptor.json').read_text())
    output.mkdir(parents=True)
    for row in base['inputs']:
        shutil.copyfile(parent/row['name'], output/row['name'])
    archive = output/'liblagom-js.a'
    archive.write_bytes(prepare.occurrences.replace_payloads(archive.read_bytes(), replacements))
    command = [str(sdk/'host/usr/lib/llvm-19/bin/llvm-ar'), 'sD', str(archive)]
    subprocess.run(command, env=dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu')), check=True)
    after = prepare.context.members(archive)
    prepare.occurrences.validate_delta(before, after, replacements)
    inputs = [dict(row, sha256=sha(output/row['name'])) for row in base['inputs']]
    validate_inputs(base['inputs'], inputs)
    evidence = output/'evidence'
    evidence.mkdir()
    shutil.copytree(parent/'evidence', evidence/'parent-evidence')
    shutil.copyfile(parent/'descriptor.json', evidence/'parent-descriptor.json')
    shutil.copyfile(parent/'liblagom-js.a', evidence/'parent-liblagom-js.a')
    shutil.copytree(compiled, evidence/'compiled')
    shutil.copytree(HERE, evidence/'recipe', ignore=shutil.ignore_patterns('__pycache__'))
    manifest = dict(before=[{k:v for k,v in row.items() if k != 'body'} for row in before],
                    after=[{k:v for k,v in row.items() if k != 'body'} for row in after],
                    changed_indices=sorted(replacements), proof=proof, symbols_command=command, llvm_ar=prepare.x86.AR,
                    scope='constant slots initialized before context publication; no root filtering/decoding/GC change; no guest acceptance')
    record(evidence/'replacement-manifest.json', manifest)
    descriptor = dict(schema=1, id=identity, architecture='x86_64', kind='context-initialization-derivative',
        accepted=False, guest_acceptance=False, parent_descriptor_sha256=prepare.PARENT,
        constant_slots_initialized=True, inputs=inputs,
        evidence={p.relative_to(output).as_posix():sha(p) for p in sorted(evidence.rglob('*')) if p.is_file()},
        packager_sha256=sha(__file__))
    record(output/'descriptor.json', descriptor)
    verify(output, sha(output/'descriptor.json'))
    prepare.presentation.readonly(output)
    print(identity+'@'+sha(output/'descriptor.json'))


def validate_inputs(before, after):
    if [(row['name'], row['kind']) for row in before] != [(row['name'], row['kind']) for row in after]:
        raise ValueError('input names/kinds/order changed')
    if [a['name'] for a,b in zip(before, after) if a != b] != ['liblagom-js.a']:
        raise ValueError('only JS archive may change')


def closed_files(candidate, descriptor):
    # Match the presentation parent's closed, regular-file bundle contract.
    expected = dict(descriptor['evidence'])
    for row in descriptor['inputs']:
        if Path(row['name']).name != row['name']:
            raise ValueError('unsafe input name')
        expected[row['name']] = row['sha256']
    actual = {}
    for path in candidate.rglob('*'):
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError('self-contained regular candidate required')
        if path.is_file() and path != candidate/'descriptor.json':
            actual[path.relative_to(candidate).as_posix()] = sha(path)
    if actual != expected:
        raise ValueError('candidate bytes/file set changed')


def verify(candidate, expected):
    if sha(candidate/'descriptor.json') != expected:
        raise ValueError('descriptor hash changed')
    descriptor = json.loads((candidate/'descriptor.json').read_text())
    if descriptor.get('architecture') != 'x86_64' or descriptor.get('kind') != 'context-initialization-derivative' or descriptor.get('accepted') is not False or descriptor.get('guest_acceptance') is not False or descriptor.get('parent_descriptor_sha256') != prepare.PARENT:
        raise ValueError('explicit unaccepted x86 derivative required')
    closed_files(candidate, descriptor)
    for row in descriptor['inputs']:
        if Path(row['name']).name != row['name'] or sha(candidate/row['name']) != row['sha256']:
            raise ValueError('candidate input changed')
    for name, digest in descriptor['evidence'].items():
        path = candidate/name
        if not name.startswith('evidence/') or '..' in Path(name).parts or path.is_symlink() or sha(path) != digest:
            raise ValueError('candidate evidence changed')
    evidence = candidate/'evidence'
    parent = json.loads((evidence/'parent-descriptor.json').read_text())
    if sha(evidence/'parent-descriptor.json') != prepare.PARENT:
        raise ValueError('exact parent descriptor required')
    validate_inputs(parent['inputs'], descriptor['inputs'])
    before = prepare.context.members(evidence/'parent-liblagom-js.a')
    if sha(evidence/'parent-liblagom-js.a') != prepare.ARCHIVE:
        raise ValueError('exact predecessor JS archive required')
    manifest = json.loads((evidence/'replacement-manifest.json').read_text())
    compiled = evidence/'compiled'
    first = next(iter(prepare.context.SOURCES))
    original = json.loads((compiled/Path(first).stem/'original-command.json').read_text())
    fixed = json.loads((compiled/Path(first).stem/'command.json').read_text())
    if not fixed[1].startswith('-I') or Path(fixed[1][2:]).name != 'include':
        raise ValueError('external context include overlay required')
    sdk = Path(original[0]).parents[5]
    authenticated, _ = proof_replacements(compiled, sdk, before, live=False,
                                          logical=Path(fixed[1][2:]).parent)
    if manifest['proof'] != authenticated:
        raise ValueError('copied complete compilation proof differs')
    objects = manifest['proof']['objects']
    if len(objects) != 4 or {row['source']:row['source_sha256'] for row in objects} != prepare.context.SOURCES:
        raise ValueError('four caller proofs required')
    replacements = {}
    for row in objects:
        run = evidence/'compiled'/Path(row['source']).stem
        if sha(run/'base.o') != row['predecessor'] or sha(run/row['member']) != row['object'] or row['index'] in replacements:
            raise ValueError('preserved predecessor/object proof changed')
        index = row['index']
        if not 0 <= index < len(before) or before[index]['name'] != row['member'] or before[index]['sha256'] != row['predecessor']:
            raise ValueError('preserved occurrence proof changed')
        replacements[index] = row['predecessor'], (run/row['member']).read_bytes()
    after = prepare.context.members(candidate/'liblagom-js.a')
    prepare.occurrences.validate_delta(before, after, replacements)
    for key, rows in (('before', before), ('after', after)):
        if manifest[key] != [{k:v for k,v in row.items() if k != 'body'} for row in rows]:
            raise ValueError('whole member manifest changed')
    return descriptor


def freeze(candidate, expected, output):
    def cache_json(path, value): input_cache.write(path, json.dumps(value, indent=2)+'\n')
    descriptor = verify(candidate, expected)
    if output.is_relative_to(candidate):
        raise ValueError('new separate freeze output required')
    input_cache.prepare(output)
    for row in descriptor['inputs']:
        input_cache.copy(candidate/row['name'], output/row['name'])
    cache_json(output/'inputs-manifest.json', descriptor['inputs'])
    input_cache.write(output/'link-inputs.txt', ''.join(row['name']+'\n' for row in descriptor['inputs'] if row['kind'] != 'resources'))
    input_cache.tree(candidate/'evidence', output/'x86-context-evidence')
    input_cache.copy(candidate/'descriptor.json', output/'x86-context-descriptor.json')
    cache_json(output/'provenance.json', dict(schema=1, architecture='x86_64', candidate_sha256=expected,
        accepted=False, parent_descriptor_sha256=prepare.PARENT, constant_slots_initialized=True))
    prepare.presentation.readonly(output)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='action', required=True)
    build_parser = sub.add_parser('build')
    for name in ('sdk', 'parent', 'compiled', 'output'):
        build_parser.add_argument(name, type=Path)
    build_parser.add_argument('identity')
    for action in ('verify', 'freeze'):
        check = sub.add_parser(action)
        check.add_argument('candidate', type=Path)
        check.add_argument('sha256')
        if action == 'freeze':
            check.add_argument('output', type=Path)
    args = parser.parse_args()
    if args.action == 'build':
        build(args.sdk.resolve(strict=True), args.parent.resolve(strict=True), args.compiled.resolve(strict=True), args.output.resolve(), args.identity)
    elif args.action == 'verify':
        verify(args.candidate.resolve(strict=True), args.sha256)
    else:
        freeze(args.candidate.resolve(strict=True), args.sha256, args.output.resolve())
