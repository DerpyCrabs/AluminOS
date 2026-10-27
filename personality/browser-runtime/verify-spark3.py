#!/usr/bin/env python3
"""Spark3 only: red mutation checks, native host tests, x86 freestanding compile."""
import hashlib,json,os,pathlib,socket,subprocess
assert socket.gethostname()=='spark-acb5'
root=pathlib.Path(__file__).resolve().parent
os.chdir(root)
executor=root.parent.parent/'services/executor'
os.environ['PATH']=str(pathlib.Path.home()/'.cargo/bin')+':'+os.environ['PATH']
os.environ['CARGO_BUILD_JOBS']='8'
out=root/'evidence';out.mkdir(exist_ok=True)
commands=[]
def run(name,args,ok=True):
    p=subprocess.run(args,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
    (out/(name+'.log')).write_text(p.stdout)
    commands.append(dict(name=name,argv=args,returncode=p.returncode))
    (out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
    print(name,p.returncode,flush=True)
    assert (p.returncode==0)==ok,p.stdout[-8000:]
    return p.stdout
for name,before,after,test in [
 ('red-cancel','!self.quitting && !s.cancelled','!self.quitting','safe_queue_order_capacity_and_cancel'),
 ('red-deadline','s.due <= now','s.due <= u64::MAX','producer_transfer_and_real_wait'),
]:
    p=executor/'src/queue.rs';s=p.read_text();assert before in s
    try:
        p.write_text(s.replace(before,after))
        log=run(name,['cargo','+nightly-2026-10-26','test','--release','-j','8','--test','owner',test],False)
        assert 'FAILED' in log and 'assertion' in log
    finally:p.write_text(s)
# Recreate B1's terminal ordinary-quit behavior: the caller/RAII regression
# must reject it before the green suite. No nonreturning owner hook is retained.
p=executor/'src/lib.rs'; source=p.read_text()
before='        self.state(|s| s.queue.quit());\n        self.changed();'
assert before in source
try:
    p.write_text(source.replace(before,before+'\n        self.backend.fatal();',1))
    log=run('red-ordinary-quit-stack',['cargo','+nightly-2026-10-26','test','--release','-j','8','--test','owner','quit_preserves_caller_and_destructors'],False)
    assert 'exit status: 73' in log,log
finally:p.write_text(source)
# A returning quit must also retire unrun captures, not merely preserve control.
p=executor/'src/lib.rs'; source=p.read_text()
before='self.retire(entry.task, false);'
assert source.count(before)==1
try:
    p.write_text(source.replace(before,'let _ = entry; // deliberately omit owner retirement',1))
    log=run('red-quit-retirement',['cargo','+nightly-2026-10-26','test','--release','-j','8','--test','owner','quit_preserves_caller_and_destructors'],False)
    assert 'FAILED' in log and 'assertion' in log,log
finally:p.write_text(source)
run('green-host',['cargo','+nightly-2026-10-26','test','--release','-j','8'])
run('x86-freestanding',['cargo','+nightly-2026-10-26','build','--release','-j','8','--target','x86_64-unknown-none'])
run('rustc',['rustc','+nightly-2026-10-26','-Vv'])
files=sorted([*root.glob('src/*.rs'),*root.glob('tests/*.rs'),root/'Cargo.toml',root/'Cargo.lock',root/'verify-spark3.py'])
files += sorted([*executor.glob('src/*.rs'),*executor.glob('tests/*.rs'),executor/'Cargo.toml'])
(out/'tested.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root.parent.parent))+'\n' for p in files))
