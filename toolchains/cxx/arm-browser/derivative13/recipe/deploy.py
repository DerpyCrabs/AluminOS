#!/usr/bin/env python3
"""Spark3 only: copy frozen inputs12 and replace exactly the diagnostic closure."""
import hashlib,json,shutil,socket,sys
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-acb5'
base=Path('/home/crab/Projects/AluminOS-cxx-arm-activation/inputs-12');out=base.with_name('inputs-13')
transfer=Path(sys.argv[1])
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
pins={'libc.a':'a1eeb7ab5bb36d44465ea065d0c0deae31091a980c1f062c8a26444238edf823','liblagom-gc.a':'87d3e1b87b508cf02bc66ed5201e105152cd49cad4ce94ccfc497354acf7d7db','allocator-bridge.o':'b328fd42568d144b6c81c9989475d7169db033e07a695ee7c614a273692ef306'}
assert sha(base/'inputs-manifest.json')=='3ae2e580bc2cbb7609c9852470e04e80931e291a23d6fbb10fd5a12b9dc9621c'
assert all(sha(transfer/name)==digest for name,digest in pins.items())
rows=json.loads((transfer/'inputs-manifest.json').read_text());before={p.name:sha(p) for p in base.glob('*.a')}
assert len(rows)==len(before)==76
assert all(sha((transfer if row['name'] in pins else base)/row['name'])==row['sha256'] for row in rows)
shutil.copytree(base,out);out.chmod(0o755)
for name in (*pins,'inputs-manifest.json','link-inputs.txt','provenance.json'):
 if (out/name).exists():(out/name).chmod(0o644)
for name in pins:shutil.copyfile(transfer/name,out/name)
(out/'inputs-manifest.json').write_bytes((transfer/'inputs-manifest.json').read_bytes())
(out/'link-inputs.txt').write_text('\n'.join(str(out/row['name']) for row in rows)+'\n')
if (out/'provenance.json').exists():(out/'inputs12-provenance.json').write_bytes((out/'provenance.json').read_bytes())
provenance=dict(architecture='aarch64',derivative=13,base='inputs-12',manifest_sha256=sha(out/'inputs-manifest.json'),artifacts=pins,execution_claim=False)
(out/'provenance.json').write_text(json.dumps(provenance,indent=2)+'\n')
changed=[p.name for p in out.glob('*.a') if sha(p)!=before[p.name]]
assert set(changed)=={'libc.a'}
assert all(sha(base/name)==digest for name,digest in before.items())
evidence=dict(inputs=str(out),changed_archives=changed,unchanged_archives=75,artifacts=pins,manifest_sha256=sha(out/'inputs-manifest.json'))
(out/'deployment13.json').write_text(json.dumps(evidence,indent=2)+'\n')
for p in out.iterdir():
 if p.is_file():p.chmod(0o444)
out.chmod(0o555)
print(json.dumps(evidence,indent=2))
