#!/usr/bin/env python3
"""Package an unaccepted single-member CPU presentation derivative."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
from prepare import COMPILER, SOURCE, transform

PARENT = 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
ARCHIVE = 'liblagom-gfx.a'
MEMBER = 'ImmutableBitmap.cpp.o'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def archive_members(path):
    """Read normal GNU ar members, retaining duplicate-name occurrence identity."""
    data = path.read_bytes()
    assert data[:8] == b'!<arch>\n', 'expected a normal archive'
    offset, long_names, result = 8, b'', []
    while offset < len(data):
        header = data[offset:offset + 60]
        assert len(header) == 60 and header[58:] == b'`\n'
        size = int(header[48:58].strip())
        begin, end = offset + 60, offset + 60 + size
        assert end <= len(data)
        name = header[:16].decode('ascii').strip()
        body = data[begin:end]
        if name == '//':
            long_names = body
        elif name not in ('/', '/SYM64/'):
            if name.startswith('/'):
                index = int(name[1:])
                terminator = long_names.index(b'/\n', index)
                name = long_names[index:terminator].decode('utf-8')
            else:
                name = name.removesuffix('/')
            assert Path(name).name == name and name not in ('', '.', '..')
            result.append(dict(name=name, sha256=hashlib.sha256(body).hexdigest()))
        offset = end + (size & 1)
    assert offset == len(data)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('parent', type=Path)
    parser.add_argument('compiled', type=Path)
    parser.add_argument('id')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    assert re.fullmatch(r'[a-zA-Z0-9_-]+', args.id)
    parent = args.parent.resolve(strict=True)
    assert sha(parent / 'descriptor.json') == PARENT
    assert not any(p.is_symlink() for p in parent.rglob('*'))
    descriptor = json.loads((parent / 'descriptor.json').read_text())
    assert descriptor['accepted'] is False and descriptor['compiler_sha256'] == COMPILER
    inputs = descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]
    for row in inputs:
        assert Path(row['name']).name == row['name'] and sha(parent / row['name']) == row['sha256']
    compiled = args.compiled.resolve(strict=True)
    compile_record = json.loads((compiled / 'compile.json').read_text())
    original = Path(compile_record['source'])
    assert compile_record['source_sha256'] == SOURCE and sha(original) == SOURCE
    assert compile_record['compiler_sha256'] == COMPILER
    assert sha(compiled / MEMBER) == compile_record['object_sha256']
    assert sha(compiled / 'ImmutableBitmap.cpp') == compile_record['transformed_sha256']
    assert (compiled / 'ImmutableBitmap.cpp').read_text() == transform(original.read_text())
    recipe = Path(__file__).resolve().parent
    assert sha(recipe / 'CPUPresentation.h') == compile_record['header_sha256']
    compiler = Path(compile_record['command'][0])
    assert sha(compiler) == COMPILER
    tools = compiler.parent
    readelf = subprocess.check_output([str(tools / 'llvm-readelf'), '-h', str(compiled / MEMBER)], text=True)
    assert 'AArch64' in readelf
    output = args.output.resolve()
    assert not output.exists() and not output.is_relative_to(parent) and not output.is_relative_to(compiled)
    output.mkdir(parents=True)
    bundle = output / args.id
    shutil.copytree(parent, bundle)
    bundle.chmod(0o755)

    def write(name, value):
        path = bundle / name
        if path.exists():
            path.chmod(0o644)
        path.write_text(json.dumps(value, indent=2) + '\n')

    before = archive_members(parent / ARCHIVE)
    order = [row['name'] for row in before]
    assert order == subprocess.check_output([str(tools / 'llvm-ar'), 't', str(parent / ARCHIVE)], text=True).splitlines()
    assert order.count(MEMBER) == 1
    (bundle / ARCHIVE).chmod(0o644)
    subprocess.run([str(tools / 'llvm-ar'), 'rDs', str(bundle / ARCHIVE), str(compiled / MEMBER)], check=True)
    after = archive_members(bundle / ARCHIVE)
    new_order = [row['name'] for row in after]
    assert new_order == order
    assert [a['name'] for a, b in zip(before, after) if a != b] == [MEMBER]
    assert next(row['sha256'] for row in after if row['name'] == MEMBER) == compile_record['object_sha256']
    for row in descriptor['archives']:
        if row['name'] != ARCHIVE:
            assert sha(bundle / row['name']) == row['sha256']
    for row in [descriptor['bridge'], descriptor['resources']]:
        assert sha(bundle / row['name']) == row['sha256']
    # Preserve inherited evidence explicitly as parent history, and describe
    # the source override rather than asserting all engine archives unchanged.
    for name in ('preparation-manifest.json', 'build-policy.json', 'audit-summary.json'):
        shutil.copyfile(parent / name, bundle / ('cpu-video-parent-' + name))
    for name in ('ImmutableBitmap.cpp', 'compile.json'):
        shutil.copyfile(compiled / name, bundle / ('cpu-video-' + name))
    shutil.copyfile(recipe / 'CPUPresentation.h', bundle / 'cpu-video-CPUPresentation.h')
    report = dict(parent_descriptor_sha256=PARENT, source_port=True, implementation_wrapper=False,
                  changed_archive=ARCHIVE, changed_member=MEMBER,
                  member_order=order, before=before, after=after,
                  compile=compile_record, source_sha256=SOURCE,
                  unchanged_archive_count=len(descriptor['archives']) - 1,
                  decoders_and_scheduling_archives_unchanged=True,
                  recipe={p.name: sha(p) for p in recipe.iterdir() if p.is_file()},
                  actual_video_rendering=False, accepted=False)
    write('cpu-video-presentation.json', report)
    preparation = json.loads((parent / 'preparation-manifest.json').read_text())
    preparation['cpu_video_presentation_override'] = dict(parent_sha256=sha(parent / 'preparation-manifest.json'),
        source='cpu-video-ImmutableBitmap.cpp', sha256=compile_record['transformed_sha256'],
        header='cpu-video-CPUPresentation.h', header_sha256=compile_record['header_sha256'])
    write('preparation-manifest.json', preparation)
    policy = json.loads((parent / 'build-policy.json').read_text())
    policy['preparation_manifest_sha256'] = sha(bundle / 'preparation-manifest.json')
    policy['cpu_video_presentation_source_port'] = True
    write('build-policy.json', policy)
    manifest = json.loads((parent / 'archive-manifest.json').read_text())
    manifest['directory'] = str(bundle)
    for row in manifest['archives']:
        row.update(source=str(bundle / row['name']), sha256=sha(bundle / row['name']))
    write('archive-manifest.json', manifest)
    old = json.loads((parent / 'audit-summary.json').read_text())
    write('audit-summary.json', dict(complete=False, accepted=False, normal_ram=str(descriptor['normal_ram']), failures=[],
        uncovered=old['uncovered'] + [dict(reason='CPU presentation source/member delta recorded; actual video and browser regression qualification pending.')],
        provenance=dict(policy=policy, manifest_sha256=sha(bundle / 'archive-manifest.json')),
        parent_audit_sha256=sha(parent / 'audit-summary.json')))

    def record(name):
        return dict(name=name, sha256=sha(bundle / name), bytes=(bundle / name).stat().st_size)

    descriptor.pop('os_only', None)
    descriptor.update(id=args.id, packager_sha256=sha(Path(__file__)), cpu_video_presentation=True,
                      engine_archives_unchanged=False, accepted=False)
    descriptor['archives'] = [record(row['name']) for row in descriptor['archives']]
    extra = ['cpu-video-presentation.json', 'cpu-video-ImmutableBitmap.cpp', 'cpu-video-compile.json',
             'cpu-video-CPUPresentation.h'] + ['cpu-video-parent-' + name for name in
                 ('preparation-manifest.json', 'build-policy.json', 'audit-summary.json')]
    descriptor['evidence'] = [record(row['name']) for row in descriptor['evidence']] + [record(name) for name in extra]
    write('descriptor.json', descriptor)
    for row in inputs:
        assert sha(parent / row['name']) == row['sha256'], 'parent changed'
    for path in bundle.iterdir():
        path.chmod(0o444)
    bundle.chmod(0o555)
    print(args.id + '@' + sha(bundle / 'descriptor.json'))


if __name__ == '__main__':
    main()
