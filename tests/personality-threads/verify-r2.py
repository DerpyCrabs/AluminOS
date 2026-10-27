#!/usr/bin/env python3
"""Reproduce capacity-drop reentry and verify the real scheduler correction."""
import os,socket,subprocess,hashlib
from pathlib import Path
assert socket.gethostname() in ('spark-a862','spark-acb5')
root=Path(__file__).resolve().parents[2]
assert 'AluminOS-runs/personality-threads-0073/source' in str(root)
os.chdir(root);os.environ['CARGO_BUILD_JOBS']='8'
e=root/'tests/personality-threads/evidence/r2-capacity';e.mkdir(exist_ok=True)
cmd=[str(Path.home()/'.cargo/bin/cargo'),'+nightly-2026-10-26','test','-p','aluminos-scheduler','-j8','--lib']
p=root/'kernel/scheduler/src/lib.rs';original=p.read_text()
try:
    assert 'let mut owners = Some((stack, tls, task));' in original
    p.write_text(original.replace('let mut owners = Some((stack, tls, task));','').replace('let (stack, tls, task) = owners.take().unwrap();',''))
    result=subprocess.run(cmd+['capacity_cleanup_admission'],stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (e/'red.log').write_bytes(result.stdout)
    assert result.returncode!=0 and b'scheduler reentry' in result.stdout and b'test result: FAILED' in result.stdout
finally:p.write_text(original)
result=subprocess.run(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
(e/'green.log').write_bytes(result.stdout)
assert result.returncode==0,result.stdout.decode()
subprocess.run(['python3','tests/personality-threads/verify-spark.py','--x86-only'],check=True)
for name in ['x86-check.log','x86-object.log','x86-symbols.log','export-check.txt','tested.sha256']:
    (e/name).write_bytes((root/'tests/personality-threads/evidence'/name).read_bytes())
files=['kernel/scheduler/src/lib.rs','kernel/scheduler/src/tests.rs','kernel/src/personality_threads.rs','tests/personality-threads/verify-r2.py']
(e/'scheduler-tested.sha256').write_text(''.join(hashlib.sha256((root/f).read_bytes()).hexdigest()+'  '+f+'\n' for f in files))
