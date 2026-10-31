#!/usr/bin/env python3
"""ARM pre-VM gate: stale/symlink fixtures cannot drive host editing."""
import argparse,os,subprocess,sys
from pathlib import Path
sys.dont_write_bytecode=True
p=argparse.ArgumentParser();p.add_argument('output',type=Path);a=p.parse_args()
root=Path(__file__).resolve().parents[3];out=a.output.resolve()
if os.uname().machine!='aarch64':raise SystemExit('ARM runner required')
if not out.is_relative_to(root/'artifacts'):raise ValueError('new ignored artifacts/ required')
out.mkdir(parents=True,exist_ok=False)
library=out/'media';library.mkdir();file=library/'arm-notes.txt'
external=out/'original.txt';original=b'Derp ARM acceptance document\n';external.write_bytes(original)
command=[sys.executable,str(root/'apps/derp/tests/native_interactions.py'),str(out/'nonexistent-boot'),str(out/'guest'),'--workflow','edit','--library',str(library)]
for case in ('stale','symlink'):
 if case=='stale':file.write_bytes(b'preserve existing edit\n')
 else:file.unlink();file.symlink_to(external)
 expected='fresh exact editable fixture required' if case=='stale' else 'editable fixture must be a regular owned file'
 with (out/f'{case}.log').open('w') as log:result=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
 assert result.returncode!=0 and expected in (out/f'{case}.log').read_text(),'wrong pre-VM rejection'
 assert not (out/'guest').exists(),'invalid editing fixture reached guest provisioning'
 assert external.read_bytes()==original,'reference fixture changed'
print('ARM stale/symlink editing fixtures rejected before VM; original bytes preserved')
