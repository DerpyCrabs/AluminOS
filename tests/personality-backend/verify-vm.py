#!/usr/bin/env python3
"""Spark3 only. Preserve prior evidence; red/green ownership and actual exports."""
from pathlib import Path
import subprocess,socket,json,hashlib,sys
assert socket.gethostname()=='spark-acb5'
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-backend-0060/source' in str(root)
out=root/'tests/personality-backend/evidence/vm-0070';out.mkdir(exist_ok=True)
cmd=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','test','--manifest-path','tests/personality-backend/Cargo.toml','-j8']
records=json.loads((out/'commands.json').read_text()) if ('--resume' in sys.argv or '--host-final' in sys.argv) else []
def run(name,success):
 p=subprocess.run(cmd,cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/name).write_bytes(p.stdout);records.append(dict(argv=cmd,exit=p.returncode,log=name))
 (out/'commands.json').write_text(json.dumps(records,indent=2)+'\n');print(name,p.returncode,flush=True)
 assert (p.returncode==0)==success,p.stdout.decode()[-6000:]
 if not success:assert b'assertion' in p.stdout and (b'test result: FAILED' in p.stdout or b'non-unwinding panic' in p.stdout),p.stdout.decode()[-6000:]
mutations=[
 ('red-whole-range.log','personality/libc/runtime/src/vm.rs',' && e.owner.bytes()==bytes',''),
 ('red-file-zero-tail.log','kernel/src/personality_backend.rs','bytes.fill(0);let mut done=0;','bytes.fill(0x55);let mut done=0;'),
 ('red-immutable-upgrade.log','personality/libc/runtime/src/v.rs','',''),
]
mutations[2]=('red-immutable-upgrade.log','personality/libc/runtime/src/vm.rs','if e.immutable && mode!=MappingAccess::ReadOnly','if false && mode!=MappingAccess::ReadOnly')
mutations += [('red-pin.log','personality/libc/runtime/src/vm.rs','if e.pins!=0','if false'),('red-quarantine.log','personality/libc/runtime/src/vm.rs','e.healthy=false;','e.healthy=true;')]
for name,file,before,after in ([] if '--host-final' in sys.argv else mutations[4:] if '--resume' in sys.argv else mutations):
 p=root/file;old=p.read_text();assert before in old
 try:p.write_text(old.replace(before,after,1));run(name,False)
 finally:p.write_text(old)
run('green-host-final.log' if '--host-final' in sys.argv else 'green-host.log',True)
paths=[root/'kernel/src/personality_backend.rs',*sorted((root/'personality/libc/runtime/src').glob('*.rs')),root/'tests/personality-backend/browser_calls.rs',root/'tests/personality-backend/helpers.rs',Path(__file__)]
(out/('tested-final.sha256' if '--host-final' in sys.argv else 'tested.sha256')).write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in paths))
