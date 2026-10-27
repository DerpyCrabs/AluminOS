#!/usr/bin/env python3
"""Spark3 immutable inputs10: copy inputs09 and replace only pinned entry archive."""
import hashlib,json,shutil,socket,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-acb5'
base=Path('/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-09')
out=base.with_name('inputs-10')
archive=Path(sys.argv[1]); manifest=Path(sys.argv[2]); name='libaluminos-browser-entry.a'
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(manifest)=='f15600e8fcc84fe8d05a1971fef34b05b507cd60da56dd2da8421190dde1ee27'
rows=json.loads(manifest.read_text());assert len(rows)==len({row['name'] for row in rows})==76
replacement=next(row for row in rows if row['name']==name)
assert sha(archive)==replacement['sha256']=='8ec46aa647267c1add5de65cd8a8a94ac69dd29699f24c72dda16e5d0e8d0e53'
assert sha(base/name)==replacement['base_sha256']
before={p.name:sha(p) for p in base.glob('*.a')}
assert len(before)==76
assert all(row['sha256']==before[row['name']] for row in rows if row['name']!=name)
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
