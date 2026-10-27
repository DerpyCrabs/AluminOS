#!/usr/bin/env python3
"""Spark1 bounded genuine ARM coalesced-wake derivative; originals preserved."""
import hashlib,json,os,shlex,shutil,socket,subprocess,difflib
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent;r=Path.home()/'Projects/AluminOS-cxx-arm';w=r/'browser-base';out=r/'refresh-06';out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
def run(n,args,cwd=None):
 args=list(map(str,args));save(n+'.command.json',dict(argv=args,cwd=str(cwd or out)))
 p=subprocess.run(args,cwd=cwd or out,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
 if p.returncode:raise SystemExit(p.stdout)
source=out/'source/Libraries/AluminOSBrowser';shutil.copytree(r/'refresh-03/source/Libraries/AluminOSBrowser',source)
original=(source/'CoreLoop.cpp').read_text();shutil.copyfile(here/'CoreLoop-wake.cpp',source/'CoreLoop.cpp');current=(source/'CoreLoop.cpp').read_text()
(out/'coalesced-wake.patch').write_text(''.join(difflib.unified_diff(original.splitlines(True),current.splitlines(True),fromfile='a/CoreLoop.cpp',tofile='b/CoreLoop.cpp')))
# Compile/test the exact helper in an explicitly isolated host queue model.
helper=current[current.index('namespace AluminOSBrowser {'):current.index('class CoreLoop final')]+ '}\n'
model=(out/'core-wake-model.cpp');model.write_text((here/'core-wake-model.cpp').read_text().replace('// PRODUCTION_HELPER',helper))
run('model-compile',['g++','-std=c++20','-O2','-Wall','-Wextra','-Werror','-pthread','-I'+str(source/'include'),model,'-o',out/'core-wake-model'])
run('model',[out/'core-wake-model'])
row=next(c for c in json.loads((w/'build/aarch64-browser/compile_commands.json').read_text()) if c['file'].endswith('/AluminOSBrowser/CoreLoop.cpp'))
args=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)));flags=[];i=1
while i<len(args):
 if args[i] in ('-c','-o'):i+=2
 else:flags.append(args[i]);i+=1
obj=out/'CoreLoop.cpp.o'
run('compile',[args[0],'-I'+str(out/'source/Libraries'),'-I'+str(source/'include'),*flags,'-ffunction-sections','-fdata-sections','-c',source/'CoreLoop.cpp','-o',obj],w/'build/aarch64-browser')
run('header',[llvm/'llvm-readelf','-h',obj]);assert 'AArch64' in (out/'header.log').read_text()
run('disassembly',[llvm/'llvm-objdump','-dr','--demangle',obj])
base=r/'refresh-03/liblagom-webview.a';dest=out/base.name;base_hash=sha(base);shutil.copyfile(base,dest)
script=(here/'build.py').read_text();ns={'hashlib':hashlib};exec(script[script.index('def members('):script.index('preserve=[]')],ns);members=ns['members']
run('archive',[llvm/'llvm-ar','rDs',dest,obj]);a,b=members(base),members(dest);assert [x[0] for x in a]==[x[0] for x in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert changed==['CoreLoop.cpp.o'];assert sha(base)==base_hash
save('preservation.json',dict(base=str(base),base_sha256=base_hash,sha256=sha(dest),changed_members=changed))
manifest=json.loads((r/'refresh-04/inputs-manifest.json').read_text())
for row in manifest:
 if row['name']==dest.name:row.update(source=str(dest),base_source=str(base),base_sha256=base_hash,sha256=sha(dest))
save('inputs-manifest.json',manifest)
save('source-pins.json',dict(recipe=sha(Path(__file__)),source=sha(source/'CoreLoop.cpp'),original=hashlib.sha256(original.encode()).hexdigest(),clang=sha(Path(args[0])),model=sha(model)))
# Replay genuine retained parent Rust/C++ link with only the WebView replacement.
cmd=json.loads((r/'refresh-04/replay-rust.command.json').read_text());cmd=[str(dest) if Path(a).name==dest.name else str(out/'parent.elf') if a==str(r/'refresh-04/parent.elf') else '--Map='+str(out/'parent.map') if a.startswith('--Map=') else a for a in cmd]
run('parent-link',cmd)
print(out,sha(dest))
