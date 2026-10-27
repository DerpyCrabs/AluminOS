#!/usr/bin/env python3
"""Run ONLY on Spark3: isolated native tests + x86 freestanding compilation.
Red mutation runs precede the unmodified green run. No guest or workspace edits.
"""
import hashlib, json, os, pathlib, socket, subprocess
assert socket.gethostname() == 'spark-acb5', 'Spark3 only'
root=pathlib.Path(__file__).resolve().parent
os.chdir(root)
os.environ['PATH']=str(pathlib.Path.home()/'.cargo/bin')+':'+os.environ['PATH']
os.environ['CARGO_BUILD_JOBS']='8'
out=root/'evidence'; out.mkdir(exist_ok=True)
commands=[]
def run(name, argv, success=True):
    p=subprocess.run(argv, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (out/(name+'.log')).write_text(p.stdout)
    commands.append({'name':name,'argv':argv,'returncode':p.returncode})
    (out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
    print(name,p.returncode,flush=True)
    assert (p.returncode==0)==success,p.stdout[-6000:]
    return p.stdout
# Wrong-size frees must fail before a real lease can be reclaimed.
for name, file, before, after, test in [
    ('red-exact-free','src/memory.rs','a.lease.base() == pointer && a.requested == size','a.lease.base() == pointer','exact_free_and_zero_fill'),
    ('red-shared-cursor','src/descriptors.rs','d.cursor += count as u64;','d.cursor = 0;','dup_shares_cursor_and_last_close_owns_file'),
    ('red-lifecycle-reentry','src/lifecycle.rs','State::Finishing | State::Finished => Ok(false)','State::Finishing | State::Finished => Ok(true)','lifecycle_reentry_and_once_only'),
]:
    path=root/file; source=path.read_text(); assert before in source
    try:
        path.write_text(source.replace(before,after))
        log=run(name,['cargo','test','--release','-j','8','--test','core',test],False)
        assert 'FAILED' in log and 'assertion' in log,log
    finally: path.write_text(source)
# C-wrapper regressions: configured principal and owning-context gate are real.
for name, before, after, test in [
    ('red-stat-principal', 'uid: self.principal.uid,', 'uid: 0,', 'c_boundary_semantics'),
    ('red-activation-context', '!self.backend.is_current_context() || self.busy.load(Ordering::Acquire)', 'self.busy.load(Ordering::Acquire)', 'fatal_and_unwind_never_cross_c'),
]:
    path=root/'src/activation.rs'; source=path.read_text(); assert before in source
    try:
        path.write_text(source.replace(before,after))
        log=run(name,['cargo','test','--release','-j','8','--test','boundary',test],False)
        assert 'FAILED' in log and 'assertion' in log,log
    finally: path.write_text(source)
run('green-host',['cargo','test','--release','-j','8'])
run('x86-freestanding',['cargo','rustc','--release','-j','8','--target','x86_64-unknown-none','--','-C','panic=unwind'])
run('rustc',['rustc','-Vv'])
files=sorted([*root.glob('src/*.rs'),*root.glob('tests/**/*.rs'),root/'Cargo.toml',root/'Cargo.lock',root/'verify-spark.py'])
(out/'tested.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.relative_to(root))+'\n' for p in files))
print('PASS: 24 C wrappers host-tested, x86 no_std rlib panic=unwind; no link/TLS/guest claim')
