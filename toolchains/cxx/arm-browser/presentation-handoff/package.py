"""Package two authenticated LibWeb fixes; preserve every other archive member."""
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
ROOT = HERE.parents[3]
sys.path.insert(0, str(ROOT / 'toolchains/cxx/native-capacity'))
spec = importlib.util.spec_from_file_location('capacity_package', ROOT / 'toolchains/cxx/native-capacity/package.py')
capacity = importlib.util.module_from_spec(spec)
spec.loader.exec_module(capacity)
from compile import sha, record, COMPILER, DATABASE, SOURCE

PARENT = 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
DOCUMENT_SOURCE = 'c13702d5c56e31bd78a58758eb24548322d68da6a75ae7721acb81ce39177b64'
DOCUMENT_ORIGINAL = '9521d108ae0819ee5ab0e3661d32c44dc33760a80306fef47a8038bdfa0aad4f'


def validate_members(before, after, expected):
    if [r['name'] for r in before] != [r['name'] for r in after]:
        raise ValueError('archive member names/order changed')
    if any(sum(r['name'] == name for r in before) != 1 for name in expected):
        raise ValueError('one occurrence of each replacement required')
    changed = {a['name'] for a, b in zip(before, after) if a != b}
    if changed != set(expected):
        raise ValueError('unrelated or missing member change')
    if any(r['sha256'] != expected[r['name']] for r in after if r['name'] in expected):
        raise ValueError('replacement member hash mismatch')


def authenticate(directory, member, source_hash, original_hash, recipe):
    proof = json.loads((directory / 'provenance.json').read_text())
    for key, expected in dict(architecture='aarch64', archive='liblagom-web.a', member=member,
            source_sha256=source_hash, original_source_sha256=original_hash,
            compiler_sha256=COMPILER, database_sha256=DATABASE,
            recipe_sha256=sha(recipe), original_unchanged=True).items():
        if proof.get(key) != expected:
            raise ValueError('object provenance mismatch: ' + key)
    for name, key in ((member, 'object_sha256'), (member.removesuffix('.o'), 'source_sha256'),
                      ('original.cpp', 'original_source_sha256'), ('command.json', 'command_sha256')):
        if sha(directory / name) != proof[key]:
            raise ValueError('compiled input changed: ' + name)
    original = json.loads((directory / 'original-command.json').read_text())
    command = json.loads((directory / 'command.json').read_text())
    for flag in ('-c', '-o'):
        original[original.index(flag) + 1] = command[command.index(flag) + 1]
    if original != command:
        raise ValueError('compile flags changed')
    return proof


def package(parent, renderer, document, sdk, output, identity):
    if not re.fullmatch(r'[a-zA-Z0-9_-]+', identity) or output.exists():
        raise ValueError('new candidate output and safe ID required')
    if any(output.is_relative_to(p) for p in (parent, renderer, document, sdk)):
        raise ValueError('output must be separate from preserved inputs')
    if sha(parent / 'descriptor.json') != PARENT:
        raise ValueError('pinned parent descriptor required')
    descriptor = json.loads((parent / 'descriptor.json').read_text())
    rows = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    if any(p.is_symlink() for p in parent.rglob('*')):
        raise ValueError('self-contained regular parent required')
    for row in rows:
        if Path(row['name']).name != row['name'] or sha(parent / row['name']) != row['sha256']:
            raise ValueError('parent bundle changed')
    proofs = [authenticate(renderer, 'RenderingThread.cpp.o', sha(HERE / 'RenderingThread.cpp'), SOURCE, HERE / 'compile.py'),
              authenticate(document, 'Document.cpp.o', DOCUMENT_SOURCE, DOCUMENT_ORIGINAL,
                           ROOT / 'toolchains/cxx/shadow-invalidation/prepare.py')]
    tools = sdk / 'host/usr/lib/llvm-19/bin'
    if sha(tools / 'clang++') != COMPILER:
        raise ValueError('pinned compiler tools required')
    output.mkdir(parents=True)
    for row in rows:
        target = output / row['name']
        shutil.copyfile(parent / row['name'], target)
        target.chmod(0o644)
    library = output / 'liblagom-web.a'
    before = capacity.archive_members(library)
    command = list(map(str, [tools / 'llvm-ar', 'rDs', library,
                             renderer / 'RenderingThread.cpp.o', document / 'Document.cpp.o']))
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk / 'host/usr/lib/aarch64-linux-gnu'))
    subprocess.run(command, env=env, check=True)
    after = capacity.archive_members(library)
    validate_members(before, after, {p['member']: p['object_sha256'] for p in proofs})
    for row in descriptor['archives']:
        if row['name'] != library.name and sha(output / row['name']) != row['sha256']:
            raise ValueError('unrelated archive changed')
    shutil.copyfile(parent / 'descriptor.json', output / 'handoff-parent-descriptor.json')
    shutil.copyfile(parent / 'audit-summary.json', output / 'handoff-parent-audit.json')
    manifest = json.loads((output / 'archive-manifest.json').read_text())
    manifest['directory'] = str(output)
    for row in manifest['archives']:
        row.update(source=str(output / row['name']), sha256=sha(output / row['name']))
    record(output / 'archive-manifest.json', manifest)
    audit = json.loads((parent / 'audit-summary.json').read_text())
    audit.update(complete=False, accepted=False)
    audit['provenance']['manifest_sha256'] = sha(output / 'archive-manifest.json')
    audit['uncovered'].append(dict(reason='Two LibWeb members changed; function regressions pass, combined guest acceptance remains open.'))
    record(output / 'audit-summary.json', audit)
    record(output / 'presentation-derivative.json', dict(parent_descriptor_sha256=PARENT,
        changed_archive=library.name, members_before=before, members_after=after,
        compiled=proofs, archive_command=command, llvm_ar_sha256=sha(tools / 'llvm-ar'),
        recipe_sha256=sha(__file__), accepted=False, guest_acceptance=False))
    def row(name):
        return dict(name=name, sha256=sha(output / name), bytes=(output / name).stat().st_size)
    descriptor.update(id=identity, os_only=False, accepted=False, packager_sha256=sha(__file__))
    descriptor['archives'] = [row(r['name']) for r in descriptor['archives']]
    names = [r['name'] for r in descriptor['evidence']] + ['handoff-parent-descriptor.json', 'handoff-parent-audit.json', 'presentation-derivative.json']
    descriptor['evidence'] = [row(name) for name in names]
    record(output / 'descriptor.json', descriptor)
    for path in output.iterdir():
        path.chmod(0o444)
    output.chmod(0o555)
    print(identity + '@' + sha(output / 'descriptor.json'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('parent', 'renderer', 'document', 'sdk', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('id')
    args = parser.parse_args()
    package(args.parent.resolve(strict=True), args.renderer.resolve(strict=True), args.document.resolve(strict=True),
            args.sdk.resolve(strict=True), args.output.resolve(), args.id)
