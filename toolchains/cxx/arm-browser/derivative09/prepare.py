#!/usr/bin/env python3
"""Spark1 genuine literal Fontconfig query + matching Engine observation derivative."""
import hashlib,json,os,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent;r=Path.home()/'Projects/AluminOS-cxx-arm';w=r/'browser-base';out=r/'refresh-09';out.mkdir()
source=out/'source';shutil.copytree(here/'source',source)
llvm=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
def run(n,args):
 save(n+'.command.json',args);p=subprocess.run(args,cwd=w/'build/aarch64-browser',text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
 if p.returncode:raise SystemExit(p.stdout)
args=json.loads((r/'refresh-03/compile-Engine.cpp.command.json').read_text())
args=[str(source/'Engine.cpp') if a.endswith('/Engine.cpp') else str(out/'Engine.cpp.o') if a.endswith('/Engine.cpp.o') else a for a in args]
run('compile-Engine',args)
run('header',[str(llvm/'llvm-readelf'),'-h',str(out/'Engine.cpp.o')]);assert 'AArch64' in (out/'header.log').read_text()
# Compile the one genuine upstream FontPlugin TU with retained compile-db flags.
import shlex
row=next(row for row in json.loads((w/'build/aarch64-browser/compile_commands.json').read_text()) if row['file'].endswith('/LibWebView/Plugins/FontPlugin.cpp'))
command=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)))
flags=[];i=1
while i<len(command):
 if command[i] in ('-c','-o'):i+=2
 else:flags.append(command[i]);i+=1
run('compile-FontPlugin',[command[0],*flags,'-ffunction-sections','-fdata-sections','-c',str(source/'FontPlugin.cpp'),'-o',str(out/'FontPlugin.cpp.o')])
base=r/'inputs-08';name='liblagom-webview.a';dest=out/name;before={p.name:sha(p) for p in base.glob('*.a')};shutil.copyfile(base/name,dest);dest.chmod(0o644)
# Use the established exact archive-member hash parser, not archive size inference.
text=(r/'recipe/build.py').read_text();ns={'hashlib':hashlib};exec(text[text.index('def members('):text.index('preserve=[]')],ns);members=ns['members']
a=members(base/name);run('archive',[str(llvm/'llvm-ar'),'rDs',str(dest),str(out/'Engine.cpp.o'),str(out/'FontPlugin.cpp.o')]);b=members(dest)
assert [x[0] for x in a]==[x[0] for x in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert set(changed)=={'Engine.cpp.o','FontPlugin.cpp.o'}
inputs=r/'inputs-09';shutil.copytree(base,inputs);inputs.chmod(0o755)
for file in (name,'inputs-manifest.json','link-inputs.txt'):(inputs/file).chmod(0o644)
shutil.copyfile(dest,inputs/name)
rows=json.loads((base/'inputs-manifest.json').read_text())
for row in rows:
 if row['name']==name:row.update(source=str(dest),base_source=str(base/name),base_sha256=before[name],sha256=sha(dest),bytes=dest.stat().st_size)
(inputs/'inputs-manifest.json').write_text(json.dumps(rows,indent=2)+'\n');(inputs/'link-inputs.txt').write_text('\n'.join(str(inputs/row['name']) for row in rows)+'\n')
assert [p.name for p in inputs.glob('*.a') if sha(p)!=before[p.name]]==[name]
assert all(sha(base/name)==digest for name,digest in before.items())
save('preservation.json',dict(base=str(base),inputs=str(inputs),changed_archives=[name],changed_members=changed,base_sha256=before[name],sha256=sha(dest),unchanged_archives=len(before)-1))
save('source-pins.json',dict(recipe=sha(Path(__file__)),engine=sha(source/'Engine.cpp'),font_plugin=sha(source/'FontPlugin.cpp'),compiler=sha(Path(args[0]))));save('inputs-manifest.json',rows)
for p in inputs.iterdir():
 if p.is_file():p.chmod(0o444)
inputs.chmod(0o555)
print(inputs,sha(dest))
