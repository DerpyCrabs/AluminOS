#!/usr/bin/env python3
"""ARM regression: diagnostic writes never follow a copied cache symlink."""
import argparse,hashlib,os,subprocess,sys
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('reference',type=Path);p.add_argument('output',type=Path);a=p.parse_args()
root=Path(__file__).resolve().parents[3];out=a.output.resolve()
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
if not out.is_relative_to(root/'artifacts'):raise ValueError('new ignored artifacts/ output required')
out.mkdir(parents=True,exist_ok=False)
source=a.reference.resolve()/'node_modules/effect/dist/Scheduler.js';data=source.read_bytes()
expected='cb25642aebaaf6b1f11c4ab5fceb10d0dc557dc5b2e2273594e2e0b44f0bb2ce'
if hashlib.sha256(data).hexdigest()!=expected:raise ValueError('wrong pinned Effect input')
external=out/'external/effect/dist/Scheduler.js';external.parent.mkdir(parents=True);external.write_bytes(data)
reference=out/'reference';modules=reference/'node_modules';modules.mkdir(parents=True)
(modules/'effect').symlink_to(external.parent.parent,target_is_directory=True)
command=[sys.executable,str(root/'apps/derp/diagnostic_scheduler.py'),str(reference),str(out/'copied'), '--bun','/bin/false']
with (out/'guard.log').open('w') as log:result=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
assert result.returncode!=0,'escaping symlink accepted'
assert hashlib.sha256(external.read_bytes()).hexdigest()==expected,'diagnostic followed copied symlink and modified a reference input'
assert 'diagnostic write escapes copy' in (out/'guard.log').read_text(),'rejection did not come from ownership guard'
print('ARM copied-symlink write rejection; reference bytes unchanged')
