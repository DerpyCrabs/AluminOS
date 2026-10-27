#!/usr/bin/env python3
"""Spark3 immutable inputs08: copy inputs07 and replace only pinned WebView archive."""
import hashlib,json,shutil,socket,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-acb5'
base=Path('/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-07')
out=base.with_name('inputs-08')
archive=Path(sys.argv[1]); manifest=Path(sys.argv[2]); name='liblagom-webview.a'
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
rows=json.loads(manifest.read_text());replacement=next(row for row in rows if row['name']==name)
assert sha(archive)==replacement['sha256']=='e683c94d0cd997d547cd3926942d3fda6a28afd60030d51cf6c708f4b6b59b3d'
assert sha(base/name)==replacement['base_sha256']
before={p.name:sha(p) for p in base.glob('*.a')}
shutil.copytree(base,out)
out.chmod(0o755)
for file in (name,'inputs-manifest.json','link-inputs.txt'):(out/file).chmod(0o644)
shutil.copyfile(archive,out/name)
(out/'inputs-manifest.json').write_text(manifest.read_text())
(out/'link-inputs.txt').write_text('\n'.join(str(out/row['name']) for row in rows)+'\n')
changed=[p.name for p in out.glob('*.a') if sha(p)!=before[p.name]]
assert changed==[name]
assert all(sha(base/name)==digest for name,digest in before.items())
evidence=dict(base=str(base),inputs=str(out),changed_archives=changed,archive_sha256=sha(out/name),unchanged_archives=len(before)-1)
if (out/'deployment.json').exists():(out/'deployment.json').chmod(0o644)
(out/'deployment.json').write_text(json.dumps(evidence,indent=2)+'\n')
for p in out.iterdir():
 if p.is_file():p.chmod(0o444)
out.chmod(0o555)
print(json.dumps(evidence,indent=2))
