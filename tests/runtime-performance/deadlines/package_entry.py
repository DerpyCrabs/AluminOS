#!/usr/bin/env python3
"""Package an explicitly unaccepted diagnostic-only frontend, preserving its parent."""
import argparse, hashlib, json, shutil
from pathlib import Path
p=argparse.ArgumentParser(description=__doc__)
p.add_argument('parent',type=Path);p.add_argument('entry',type=Path);p.add_argument('output',type=Path)
a=p.parse_args()
inputs=json.loads((a.entry/'inputs.json').read_text())
parent=json.loads((a.parent/'descriptor.json').read_text())
assert inputs['diagnostic_only'] is True and inputs['official_score'] is False
assert inputs['compiler_sha256']==parent['compiler_sha256']
for name,key in [('entry.cpp','source_sha256'),('libaluminos-browser-entry.a','archive_sha256')]:
 assert hashlib.sha256((a.entry/name).read_bytes()).hexdigest()==inputs[key]
assert not a.output.exists()
shutil.copytree(a.parent,a.output)
b=a.output
b.chmod(0o755)
for f in b.iterdir():
 if f.is_file(): f.chmod(0o644)
def digest(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def read(n):return json.loads((b/n).read_text())
def write(n,d):(b/n).write_text(json.dumps(d,indent=2)+'\n')
d=read('descriptor.json');d['id']=b.name;d['diagnostic_only']=True;d['official_score_eligible']=False
name='libaluminos-browser-entry.a'
shutil.copyfile(a.entry/name,b/name)
for row in d['archives']:
 if row['name']==name:row.update(sha256=digest(b/name),bytes=(b/name).stat().st_size)
m=read('archive-manifest.json');m['directory']=str(b)
for row in m['archives']:
 if row['name']==name:row.update(sha256=digest(b/name),bytes=(b/name).stat().st_size)
write('archive-manifest.json',m)
audit=read('audit-summary.json')
audit['parent_audit_sha256']=digest(a.parent/'audit-summary.json')
audit['provenance']['manifest_sha256']=digest(b/'archive-manifest.json')
audit['uncovered'].append({'reason':'Diagnostic entry archive replaced for synchronous phase markers; parent audit does not cover this replacement. Never eligible for official scores or promotion.'})
write('audit-summary.json',audit)
for f in ('entry.cpp','entry.h','inputs.json','compile-command.json','compile.log','compile.status'):
 target='deadline-'+f;shutil.copyfile(a.entry/f,b/target)
 d['evidence'].append({'name':target,'sha256':digest(b/target)})
for row in d['evidence']:row['sha256']=digest(b/row['name'])
write('descriptor.json',d)
assert all(digest(b/r['name'])==r['sha256'] for r in d['archives'])
print(b.name+'@'+digest(b/'descriptor.json'))
