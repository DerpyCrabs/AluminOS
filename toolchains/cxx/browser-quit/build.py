#!/usr/bin/env python3
"""Rebuild exactly two x86 native adapter objects, preserve all original inputs."""
import hashlib,json,os,shlex,shutil,socket,subprocess
from pathlib import Path
if socket.gethostname().split('.')[0]!='spark-a862': raise SystemExit('Spark2 only')
w=Path.home()/'Projects/AluminOS-cxx-entry'; here=Path(__file__).resolve().parent
out=w/'build/x86_64-browser-quit'
if out.exists(): raise SystemExit('Output exists; preserve previous run')
out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'): os.environ.pop(k,None)
def digest(p): return hashlib.file_digest(p.open('rb'),'sha256').hexdigest()
def save(n,v): (out/n).write_text(json.dumps(v,indent=2)+'\n')
def run(n,args,cwd=None):
    args=list(map(str,args));save(n+'.command.json',args)
    p=subprocess.run(args,cwd=cwd or w/'build/x86_64-browser',stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
    (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
    if p.returncode: raise SystemExit(p.stdout)
    return p.stdout
old=w/'build/x86_64-browser/lib/liblagom-webview.a'
records=json.loads((here/'sources.lock.json').read_text())
inputs=[old,w/'build/x86_64-browser/compile_commands.json',here/'build.py',here/'apply.py',here/'sources.lock.json',here/'native-quit.patch']
inputs += [w/'native-source/ladybird'/r['path'] for r in records]
inputs += [here.parents[2]/'personality/libc/browser'/Path(r['path']).relative_to('Libraries/AluminOSBrowser') for r in records]
inputs += [llvm/n for n in ('clang++','llvm-ar','llvm-nm','ld.lld')]
manifest=[{'path':str(p),'sha256':digest(p)} for p in inputs]
lock=here/'inputs.lock.json'
if lock.exists() and json.loads(lock.read_text())!=manifest: raise SystemExit('Input pin mismatch')
save('inputs.lock.json',manifest)
source=out/'source'
for r in records:
    p=source/r['path']; p.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(w/'native-source/ladybird'/r['path'],p)
run('apply-layer',['python3',here/'apply.py',source])
# The exact layer result must equal the shared authoritative adapter source.
for r in records:
    shared=here.parents[2]/'personality/libc/browser'/Path(r['path']).relative_to('Libraries/AluminOSBrowser')
    assert (source/r['path']).read_bytes()==shared.read_bytes(),str(shared)
commands=json.loads((w/'build/x86_64-browser/compile_commands.json').read_text())
objects=[]
for name in ('CoreLoop.cpp','EventLoop.cpp'):
    base=next(c for c in commands if c['file'].endswith('/AluminOSBrowser/'+name))
    args=shlex.split(base['command']); flags=[]; i=1
    while i<len(args):
        if args[i] in ('-c','-o'): i+=2
        else: flags.append(args[i]);i+=1
    obj=out/(name+'.o');objects.append(obj)
    run('compile-'+name,[args[0],'-I'+str(source/'Libraries'),'-I'+str(source/'Libraries/AluminOSBrowser/include'),*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',source/'Libraries/AluminOSBrowser'/name,'-o',obj])
    run('undefined-'+name,[llvm/'llvm-nm','--undefined-only','--demangle',obj])
    run('disassembly-'+name,[llvm/'llvm-objdump','-dr','--demangle',obj])
    run('header-'+name,[llvm/'llvm-readelf','-h',obj])
    undefined=(out/('undefined-'+name+'.log')).read_text()
    assert 'aluminos_browser_v1_quit_requested' in undefined
    assert not any(line.split()[-1] in ('exit','_exit','quick_exit','pthread_exit') for line in undefined.splitlines() if line.split())
replacement=out/old.name;shutil.copyfile(old,replacement)
run('archive',[llvm/'llvm-ar','rD',replacement,*objects])
run('index',[llvm/'llvm-ar','sD',replacement])
members=run('members-before',[llvm/'llvm-ar','t',old]).splitlines()
assert members==run('members-after',[llvm/'llvm-ar','t',replacement]).splitlines()
changed=[]
for member in members:
    original=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(old),member])
    rebuilt=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(replacement),member])
    if original!=rebuilt: changed.append(member)
assert sorted(changed)==['CoreLoop.cpp.o','EventLoop.cpp.o'],changed
for r in manifest: assert digest(Path(r['path']))==r['sha256'],r['path']
save('preservation.json',{'changed_members':changed,'original_archive_sha256':digest(old),'replacement_archive_sha256':digest(replacement),'old_source_unchanged':True})
save('summary.json',{'target':'x86_64-unknown-aluminos','jobs':1,'rebuilt_objects':changed,'execution_claim':False,'native_queue_exports':7})
save('artifacts.json',[{'path':str(p),'bytes':p.stat().st_size,'sha256':digest(p)} for p in [replacement,*objects]])
print('Compiled two native quit adapters; preserved original LibWebView and source tree')
