#!/usr/bin/env python3
"""Focused audit regressions. Spark only, eight jobs, no VM/hardware claims."""
import os,socket,subprocess,hashlib
from pathlib import Path
assert socket.gethostname() in ('spark-a862','spark-acb5')
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-threads-0073/source' in str(root)
os.chdir(root);os.environ['CARGO_BUILD_JOBS']='8'
e=root/'tests/personality-threads/evidence/p1-fix';e.mkdir(exist_ok=True)
cmd=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','test','--manifest-path','tests/personality-threads/Cargo.toml','-j8']
p=root/'personality/libc/thread-runtime/src/mapping.rs';original=p.read_text()
for name,before,after in [
    ('red-remaining','remaining>=MAPPING_ALLOWANCE','remaining>=0'),
    ('red-owner','stack.size>=MIN_STACK','stack.size>=1'),
    ('red-fatal-unwind','Err(_)=>fatal()','Err(_)=>panic!("incorrect unwind")'),
]:
    try:
        assert before in original
        p.write_text(original.replace(before,after))
        result=subprocess.run(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
        (e/(name+'.log')).write_bytes(result.stdout)
        assert result.returncode!=0 and b'test result: FAILED' in result.stdout,result.stdout.decode()
        print(name,'assertion failure',flush=True)
    finally:p.write_text(original)
result=subprocess.run(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
(e/'green.log').write_bytes(result.stdout)
assert result.returncode==0,result.stdout.decode()
print('green host',flush=True)
files=['personality/libc/thread-runtime/src/lib.rs','personality/libc/thread-runtime/src/mapping.rs','kernel/src/personality_threads.rs','tests/personality-threads/src/lib.rs','tests/personality-threads/verify-p1.py']
(e/'tested.sha256').write_text(''.join(hashlib.sha256((root/p).read_bytes()).hexdigest()+'  '+p+'\n' for p in files))
