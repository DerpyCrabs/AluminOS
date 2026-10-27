#!/usr/bin/env python3
"""Spark3 inputs11: preserve all75 other archives; genuine libc and bridge only."""
import hashlib,json,shutil,socket,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-acb5'
base=Path('/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-10');out=base.with_name('inputs-11')
libc,bridge,manifest=map(Path,sys.argv[1:4])
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
assert sha(base/'inputs-manifest.json')=='f15600e8fcc84fe8d05a1971fef34b05b507cd60da56dd2da8421190dde1ee27'
assert sha(libc)=='4aa3e2bb9ffa23ecc36de31479eecf90d07a53d556c6e38eb0846d5cf794abbd'
assert sha(bridge)=='12395c72a2cd8e239f0c838db86ff8bec5348372d7cbc744bd3cdc5c0c233f82'
rows=json.loads(manifest.read_text());before={p.name:sha(p) for p in base.glob('*.a')}
assert len(rows)==len(before)==76
assert all(sha(libc if row['name']=='libc.a' else base/row['name'])==row['sha256'] for row in rows)
shutil.copytree(base,out);out.chmod(0o755)
for name in ('libc.a','inputs-manifest.json','link-inputs.txt'):(out/name).chmod(0o644)
shutil.copyfile(libc,out/'libc.a');shutil.copyfile(bridge,out/'allocator-bridge.o')
(out/'inputs-manifest.json').write_text(manifest.read_text());(out/'link-inputs.txt').write_text('\n'.join(str(out/row['name']) for row in rows)+'\n')
changed=[p.name for p in out.glob('*.a') if sha(p)!=before[p.name]];assert changed==['libc.a']
assert all(sha(base/name)==digest for name,digest in before.items())
evidence=dict(base=str(base),inputs=str(out),changed_archives=changed,unchanged_archives=75,libc_sha256=sha(out/'libc.a'),allocator_bridge_sha256=sha(out/'allocator-bridge.o'))
(out/'deployment11.json').write_text(json.dumps(evidence,indent=2)+'\n')
for p in out.iterdir():
 if p.is_file():p.chmod(0o444)
out.chmod(0o555)
print(json.dumps(evidence,indent=2))
