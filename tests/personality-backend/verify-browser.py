#!/usr/bin/env python3
"""Spark3 native C-export/real FileStore regressions + real x86 object, no guest."""
from pathlib import Path
import hashlib,json,subprocess,socket
assert socket.gethostname()=='spark-acb5'
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-backend-0060/source' in str(root)
out=root/'tests/personality-backend/evidence'
command=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','test','--manifest-path','tests/personality-backend/Cargo.toml','-j8']
records=[]
def run(name,args,success=True):
 p=subprocess.run(args,cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/name).write_bytes(p.stdout);records.append({'argv':args,'log':name,'exit':p.returncode})
 (out/'browser-commands.json').write_text(json.dumps(records,indent=2)+'\n');print(name,p.returncode,flush=True)
 assert (p.returncode==0)==success,p.stdout.decode()[-10000:]
 if not success:assert b'assertion' in p.stdout and b'FAILED' in p.stdout,p.stdout.decode()
mutations=[
 ('red-browser-dirent.log','personality/libc/runtime/src/directory.rs','&next.to_le_bytes()','&0u64.to_le_bytes()'),
 ('red-browser-pread.log','personality/libc/runtime/src/descriptors.rs','b.read_at(&d.file, offset as u64, out)?','b.read_at(&d.file, 0, out)?'),
 ('red-browser-capability.log','kernel/src/personality_backend.rs','let p=self.directory_path(i,bytes)?;self.open(&p,options,now)','let p=self.directory_path(0,bytes)?;self.open(&p,options,now)'),
 ('red-browser-readonly.log','kernel/src/personality_backend.rs','let permissions = Permissions { read: true, write: false, execute: kind == FileKind::Directory };','let permissions = Permissions { read: true, write: true, execute: kind == FileKind::Directory };'),
]
for name,file,before,after in mutations:
 path=root/file;original=path.read_text();assert before in original,(file,before)
 try:
  path.write_text(original.replace(before,after,1));run(name,command,False)
 finally:path.write_text(original)
run('green-browser.log',command)
run('browser-x86-driver.log',['python3','tests/personality-backend/verify-spark.py','--x86-only'])
imports=set((root/'personality/libc/browser-entry/evidence/native-memory/undefined.txt').read_text().splitlines())
exports=set((root/'tests/personality-backend/expected-exports.txt').read_text().splitlines())
remaining=sorted(x for x in imports-exports if x.startswith('aluminos_libc'))
assert remaining==sorted('aluminos_libc_v1_'+x for x in ['AllocateTcb','Clone','Exit','GetCurrentStackInfo','PrepareStack']),remaining
(out/'browser-pending.txt').write_text('\n'.join(remaining)+'\n')
paths=[root/'kernel/src/personality_backend.rs',*sorted((root/'personality/libc/runtime/src').glob('*.rs')),root/'tests/personality-backend/browser_calls.rs',root/'tests/personality-backend/helpers.rs',root/'tests/personality-backend/verify-browser.py']
(out/'browser-tested.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in paths))
