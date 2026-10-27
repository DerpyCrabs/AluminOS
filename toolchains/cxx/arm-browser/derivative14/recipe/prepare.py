#!/usr/bin/env python3
"""Pinned ARM native-surface derivative; replace three genuine archive members."""
import hashlib, json, os, shlex, shutil, socket, subprocess, sys
from pathlib import Path
assert socket.gethostname().split('.')[0] == 'spark-13c3', 'Spark1 only'
here = Path(__file__).resolve().parent.parent
base = Path('/home/crab/Projects/AluminOS-cxx-arm')
w = base / 'browser-base'
out = Path(sys.argv[1]); out.mkdir()
llvm = w / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(w/'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'): os.environ.pop(key, None)
def sha(p):
    with p.open('rb') as f: return hashlib.file_digest(f,'sha256').hexdigest()
def save(name, obj): (out/name).write_text(json.dumps(obj, indent=2)+'\n')
def run(name, args):
    args = list(map(str,args)); save(name+'.command.json',args)
    with (out/(name+'.log')).open('w') as log:
        r = subprocess.run(args,cwd=w/'build/aarch64-browser',stdout=log,stderr=subprocess.STDOUT)
    (out/(name+'.status')).write_text(str(r.returncode)+'\n')
    if r.returncode: raise SystemExit(name+' failed; see log')
assert sha(llvm/'clang++') == '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
baseline = json.loads((here/'inputs13-manifest.json').read_text())
assert len(baseline) == 76
for record in baseline:
    assert sha(base/'inputs-13'/record['name']) == record['sha256'], record['name']
assert sha(base/'inputs-13/allocator-bridge.o') == 'b328fd42568d144b6c81c9989475d7169db033e07a695ee7c614a273692ef306'
source = out/'source'; shutil.copytree(here/'source',source)
save('sources.json',{str(p.relative_to(source)):sha(p) for p in source.rglob('*') if p.is_file()})
commands=json.loads((w/'build/aarch64-browser/compile_commands.json').read_text())
objects={}
for name, relative in [('NativeView.cpp','Libraries/AluminOSBrowser/NativeView.cpp'),('RenderingThread.cpp','Libraries/LibWeb/HTML/RenderingThread.cpp'),('BackingStoreManager.cpp','Libraries/LibWeb/Painting/BackingStoreManager.cpp')]:
    row=next(c for c in commands if c['file'].endswith('/'+name))
    args=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)))
    flags=[];i=1
    while i<len(args):
        if args[i] in ('-c','-o'): i+=2
        else: flags.append(args[i]);i+=1
    obj=out/(name+'.o');objects[name]=obj
    run('compile-'+name,[args[0],'-I'+str(source/'Libraries'),'-I'+str(source/'Libraries/AluminOSBrowser/include'),'-DALUMINOS_NATIVE_SURFACES=1',*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics','-c',source/relative,'-o',obj])
    run('elf-'+name,[llvm/'llvm-readelf','-h',obj])
    assert 'AArch64' in (out/('elf-'+name+'.log')).read_text()
# Preserve the entire accepted closure; only these named members may change.
inputs=out/'inputs-14';shutil.copytree(base/'inputs-13',inputs); inputs.chmod(0o755)
for p in inputs.iterdir(): p.chmod(0o644)
for lib,names in [('liblagom-web.a',['RenderingThread.cpp','BackingStoreManager.cpp']),('liblagom-webview.a',['NativeView.cpp'])]:
    run('archive-'+lib,[llvm/'llvm-ar','rDs',inputs/lib,*[objects[n] for n in names]])
records=json.loads((here/'inputs13-manifest.json').read_text())
for r in records:
    p=inputs/r['name'];r['source']=str(p);r['sha256']=sha(p)
    if 'bytes' in r:r['bytes']=p.stat().st_size
save('inputs-manifest.json',records)
save('tools.json',{n:sha(llvm/n) for n in ('clang++','llvm-ar','llvm-readelf')})
save('configuration.json',dict(jobs=1,base='inputs-13',define='ALUMINOS_NATIVE_SURFACES=1',changed_members={ 'liblagom-web.a':['RenderingThread.cpp.o','BackingStoreManager.cpp.o'],'liblagom-webview.a':['NativeView.cpp.o']},guest_acceptance=False))
print(out)
