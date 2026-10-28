#!/usr/bin/env python3
"""Build an isolated diagnostic derivative of the normal01 trial on Spark2.

Reuse actual compile commands and preserve every unchanged archive. Never
modify the parent closure, activate a bundle, or claim complete provenance.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import subprocess


def sha(p):
    with p.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def write(p, value):
    p.write_text(json.dumps(value, indent=2) + '\n')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('output', type=Path)
    ap.add_argument('id')
    a = ap.parse_args()
    assert socket.gethostname().split('.')[0] == 'spark-a862'
    assert a.id.isascii() and a.id.replace('-', '').replace('_', '').isalnum()
    root = Path('/home/crab/Projects/AluminOS-closure15-normal01')
    parent = root / 'trial-bundle'
    assert sha(parent/'descriptor.json') == '38982b438c58e4862831530b2f6c80b88a9043310fef0fe4c4ad2043c145235b'
    descriptor = json.loads((parent/'descriptor.json').read_text())
    for row in descriptor['archives'] + descriptor['evidence'] + [descriptor['bridge'], descriptor['resources']]:
        assert sha(parent/row['name']) == row['sha256'], row['name']
    out = a.output.absolute()
    assert not out.exists() and not out.resolve().is_relative_to(root)
    out.mkdir()
    recipe = out/'recipe'
    shutil.copytree(Path(__file__).resolve().parent, recipe)
    work = root/'work'
    tools = work/'host/usr/lib/llvm-19/bin'
    os.environ['LD_LIBRARY_PATH'] = str(work/'host/usr/lib/aarch64-linux-gnu')
    assert sha(tools/'clang++') == descriptor['compiler_sha256']
    commands = []
    def run(argv, cwd=out):
        record = dict(argv=list(map(str, argv)), cwd=str(cwd))
        commands.append(record)
        write(out/'commands.json', commands)
        result = subprocess.run(record['argv'], cwd=cwd)
        record['returncode'] = result.returncode
        write(out/'commands.json', commands)
        result.check_returncode()
    source = out/'source'
    run(['python3', recipe/'instrument.py', '--source', work/'native-source/ladybird',
         '--destination', source, '--profile-header', 'profile.h'])
    transform = json.loads((source/'aluminos-runtime-profile-transform.json').read_text())
    bundle = out/'trial-bundle'
    shutil.copytree(parent, bundle)
    bundle.chmod(0o755)
    for p in bundle.iterdir():
        p.chmod(0o644)
    database = work/'build/aarch64-browser/compile_commands.json'
    rows = json.loads(database.read_text())
    objects = out/'objects'; objects.mkdir()
    def compile_file(original, replacement, obj, extra=()):
        matches = [r for r in rows if r['file'].endswith(original)]
        assert len(matches) == 1, original
        r = matches[0]
        args = r.get('arguments') or shlex.split(r['command'])
        assert sha(Path(args[0])) == descriptor['compiler_sha256']
        flags = []; i = 1
        while i < len(args):
            if args[i] in ('-c', '-o', '-MQ', '-MF', '-MT'):
                i += 2
            elif args[i] in ('-MD', '-MMD'):
                i += 1
            else:
                flags.append(args[i]); i += 1
        assert '-mno-strict-align' in flags and '-mstrict-align' not in flags
        run([args[0], '-I'+str(recipe), '-I'+str(Path(r['file']).parent),
             *extra, *flags, '-ffunction-sections', '-fdata-sections',
             '-MD', '-MF', str(obj)+'.d', '-c', replacement, '-o', obj], Path(r['directory']))
    archives = {
        'Libraries/LibJS/Bytecode/Interpreter.cpp': 'liblagom-js.a',
        'Libraries/LibGC/Heap.cpp': 'liblagom-gc.a',
        'Libraries/LibWeb/DOM/Document.cpp': 'liblagom-web.a',
        'Libraries/LibWeb/Painting/DisplayList.cpp': 'liblagom-web.a',
    }
    replaced = []
    for name, archive in archives.items():
        obj = objects/(Path(name).name+'.o')
        listing = subprocess.check_output([tools/'llvm-ar', 't', parent/archive], text=True).splitlines()
        assert listing.count(obj.name) == 1, (archive, obj.name)
        compile_file('/'+name, source/name, obj)
        run([tools/'llvm-ar', 'rD', bundle/archive, obj])
        replaced.append(dict(archive=archive, member=obj.name, sha256=sha(obj)))
    entry = work/'entry/entry.cpp'
    assert sha(entry) == 'c23e8ef0372f7e959297027845030090d47416f58e23359c58f14454f18aa633'
    text = entry.read_text()
    anchor = '    return aluminos_browser_v1_quit_requested() ? ALUMINOS_BROWSER_ENTRY_STATE : last_status;'
    assert text.count(anchor) == 1
    text = '#include "native-export.h"\n'+text.replace(anchor, '    aluminos_runtime_profile_sample();\n'+anchor)
    new_entry = out/'entry.cpp'; new_entry.write_text(text)
    entry_objects = []
    for src in (new_entry, recipe/'profile.cpp', recipe/'native-export.cpp'):
        obj = objects/(src.stem+'.o')
        compile_file('/AluminOSBrowser/Engine.cpp', src, obj, ['-I'+str(work/'entry')])
        entry_objects.append(obj)
    (bundle/'libaluminos-browser-entry.a').unlink()
    run([tools/'llvm-ar', 'rcsD', bundle/'libaluminos-browser-entry.a', *entry_objects])
    # Distinguish inherited full-closure audit from this measured derivative.
    # The parent report is retained verbatim; it is not relabelled as an audit
    # of instrumented objects.
    shutil.copyfile(parent/'audit-summary.json', bundle/'parent-audit-summary.json')
    manifest = json.loads((bundle/'archive-manifest.json').read_text())
    manifest['directory'] = str(bundle)
    for r in manifest['archives']:
        r.update(source=str(bundle/r['name']), sha256=sha(bundle/r['name']))
    write(bundle/'archive-manifest.json', manifest)
    derivative = dict(parent_descriptor_sha256=sha(parent/'descriptor.json'),
        compile_database_sha256=sha(database), transformed=transform,
        entry_source_sha256=sha(entry), entry_transformed_sha256=sha(new_entry),
        replaced=replaced, entry_objects=[dict(name=p.name, sha256=sha(p)) for p in entry_objects],
        recipe={p.name: sha(p) for p in recipe.iterdir() if p.is_file()}, commands=commands,
        sampling='cumulative wall time, every >=5s after owner pump; active intervals absent',
        presentation_instrumented=False, accepted=False)
    write(bundle/'profile-derivative.json', derivative)
    old_audit = json.loads((parent/'audit-summary.json').read_text())
    audit = dict(complete=False, accepted=False, normal_ram='1', failures=[],
        uncovered=old_audit['uncovered']+[dict(reason='Diagnostic derivative: original complete-closure audit applies only to unchanged archives; changed object commands and identities are in profile-derivative.json. Guest and overhead acceptance pending.')],
        provenance=dict(policy=json.loads((bundle/'build-policy.json').read_text()),
                        manifest_sha256=sha(bundle/'archive-manifest.json')),
        parent_audit_sha256=sha(parent/'audit-summary.json'))
    write(bundle/'audit-summary.json', audit)
    def record(name):
        p=bundle/name
        return dict(name=name, sha256=sha(p), bytes=p.stat().st_size)
    descriptor['id']=a.id
    descriptor['archives']=[record(r['name']) for r in descriptor['archives']]
    descriptor['evidence']=[record(r['name']) for r in descriptor['evidence']]+[record('parent-audit-summary.json'),record('profile-derivative.json')]
    descriptor['packager_sha256']=sha(Path(__file__))
    descriptor['diagnostic_profile']=True
    write(bundle/'descriptor.json', descriptor)
    for p in bundle.iterdir():
        p.chmod(0o444)
    bundle.chmod(0o555)
    print(a.id+'@'+sha(bundle/'descriptor.json'))


if __name__ == '__main__':
    main()
