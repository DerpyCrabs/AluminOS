#!/usr/bin/env python3
"""Freeze an OS allocator derivative on Spark3; preserve every other member."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import shutil
import subprocess

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('parent', type=Path)
p.add_argument('objects', type=Path)
p.add_argument('output', type=Path)
a = p.parse_args()
if platform.node() != 'spark-acb5':
    p.error('Packaging is restricted to spark-3.')
parent, objects, output = a.parent.resolve(), a.objects.resolve(), a.output.resolve()
sha = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
def write(name, value):
    (output/name).write_text(json.dumps(value, indent=2)+'\n')
assert sha(parent/'descriptor.json') == 'd9314e4d8d6812fa186f252c0279e688d87534f815feaf4d85e6ba00693b235c'
proof = json.loads((objects/'proof.json').read_text())
assert proof['parent_descriptor_sha256'] == sha(parent/'descriptor.json')
assert proof['parent_libc_sha256'] == sha(parent/'libc.a')
changed = {'rpmalloc-rpmalloc.o', 'rpmalloc-native.o'}
assert set(proof['members']) == changed
for name in changed:
    assert sha(objects/name) == proof['members'][name]
descriptor = json.loads((parent/'descriptor.json').read_text())
for record in descriptor['archives']:
    assert sha(parent/record['name']) == record['sha256']
shutil.copytree(parent, output)
output.chmod(0o755)
for path in output.iterdir():
    if path.is_file(): path.chmod(0o644)
subprocess.run(['ar', 'rD', str(output/'libc.a'), *[str(objects/n) for n in sorted(changed)]], check=True)
def members(archive):
    names = subprocess.check_output(['ar', 't', str(archive)], text=True).splitlines()
    assert len(names) == len(set(names)), 'ambiguous duplicate archive member'
    return {n: hashlib.sha256(subprocess.check_output(['ar', 'p', str(archive), n])).hexdigest() for n in names}
old, new = members(parent/'libc.a'), members(output/'libc.a')
assert old.keys() == new.keys()
assert {n for n in old if old[n] != new[n]} == changed
for record in descriptor['archives']:
    if record['name'] != 'libc.a': assert sha(output/record['name']) == record['sha256']
for name in ('descriptor.json', 'audit-summary.json', 'os-derivative.json'):
    shutil.copyfile(parent/name, output/('reserve-parent-'+name))
manifest = json.loads((output/'archive-manifest.json').read_text())
manifest['directory'] = str(output)
for record in manifest['archives']:
    record.update(source=str(output/record['name']), sha256=sha(output/record['name']))
write('archive-manifest.json', manifest)
write('os-derivative.json', dict(parent_descriptor_sha256=sha(parent/'descriptor.json'),
    os_only=True, ladybird_archives_unchanged=True, accepted=False,
    changes=proof, libc_member_hashes=new,
    limitation='Commit on demand; decommit explicitly unsupported. Runtime and performance acceptance pending.'))
audit = json.loads((parent/'audit-summary.json').read_text())
audit.update(complete=False, accepted=False,
    parent_audit_sha256=sha(parent/'audit-summary.json'))
audit['uncovered'] = audit['uncovered'] + [dict(reason='Reserve/commit allocator derivative: two changed members verified; runtime acceptance separate.')]
audit['provenance']['manifest_sha256'] = sha(output/'archive-manifest.json')
write('audit-summary.json', audit)
def record(name):
    return dict(name=name, sha256=sha(output/name), bytes=(output/name).stat().st_size)
descriptor.update(id=output.name, accepted=False, os_only=True, diagnostic_profile=False,
                  packager_sha256=sha(Path(__file__)))
descriptor['archives'] = [record(r['name']) for r in descriptor['archives']]
names = list(dict.fromkeys([r['name'] for r in descriptor['evidence']] +
    ['os-derivative.json', 'reserve-parent-descriptor.json', 'reserve-parent-audit-summary.json', 'reserve-parent-os-derivative.json']))
descriptor['evidence'] = [record(n) for n in names]
write('descriptor.json', descriptor)
for path in output.iterdir():
    if path.is_file(): path.chmod(0o444)
output.chmod(0o555)
print(output.name+'@'+sha(output/'descriptor.json'))
