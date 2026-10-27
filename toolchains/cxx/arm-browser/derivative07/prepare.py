#!/usr/bin/env python3
"""Spark1 genuine pinned entry TU only; preserve all inputs06 other than entry."""
import hashlib,json,os,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent
root=Path.home()/'Projects/AluminOS-cxx-arm';base=root/'inputs-06';out=root/'refresh-07';out.mkdir()
source=out/'source';shutil.copytree(here/'source',source)
llvm=root/'browser-base/host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(root/'browser-base/host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(key,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(name,value):(out/name).write_text(json.dumps(value,indent=2)+'\n')
def run(name,args):
 save(name+'.command.json',args)
 p=subprocess.run(args,cwd=root/'browser-base/build/aarch64-browser',text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(name+'.log')).write_text(p.stdout);(out/(name+'.status')).write_text(str(p.returncode)+'\n')
 if p.returncode:raise SystemExit(p.stdout)
args=json.loads((root/'refresh-03/compile-entry.command.json').read_text())
args=[str(source/'entry.cpp') if a.endswith('/entry.cpp') else str(out/'entry.o') if a.endswith('/entry.o') else a for a in args]
run('compile-entry',args)
run('header',[str(llvm/'llvm-readelf'),'-h',str(out/'entry.o')]);assert 'AArch64' in (out/'header.log').read_text()
run('symbols',[str(llvm/'llvm-nm'),'--defined-only',str(out/'entry.o')]);assert 'aluminos_browser_entry_v1_observe' in (out/'symbols.log').read_text()
archive='libaluminos-browser-entry.a';shutil.copyfile(base/archive,out/archive)
run('archive',[str(llvm/'llvm-ar'),'rDs',str(out/archive),str(out/'entry.o')])
run('members',[str(llvm/'llvm-ar'),'t',str(out/archive)]);assert (out/'members.log').read_text().splitlines()==['entry.o']
manifest=json.loads((base/'inputs-manifest.json').read_text());before={p.name:sha(p) for p in base.glob('*.a')}
inputs=root/'inputs-07';shutil.copytree(base,inputs)
(inputs/archive).chmod(0o644)
shutil.copyfile(out/archive,inputs/archive)
for row in manifest:
 if row['name']==archive:row.update(source=str(out/archive),base_source=str(base/archive),base_sha256=before[archive],sha256=sha(out/archive),bytes=(out/archive).stat().st_size)
(inputs/'inputs-manifest.json').chmod(0o644)
(inputs/'link-inputs.txt').chmod(0o644)
(inputs/'inputs-manifest.json').write_text(json.dumps(manifest,indent=2)+'\n')
(inputs/'link-inputs.txt').write_text('\n'.join(str(inputs/row['name']) for row in manifest)+'\n')
changed=[p.name for p in inputs.glob('*.a') if sha(p)!=before[p.name]];assert changed==[archive]
assert all(sha(base/name)==value for name,value in before.items())
save('preservation.json',dict(base=str(base),inputs=str(inputs),changed_archives=changed,base_sha256=before[archive],sha256=sha(inputs/archive)))
save('source-pins.json',dict(recipe=sha(Path(__file__)),entry_cpp=sha(source/'entry.cpp'),entry_h=sha(source/'entry.h'),compiler=sha(Path(args[0])),retained_command=sha(root/'refresh-03/compile-entry.command.json')))
save('inputs-manifest.json',manifest)
print(inputs,sha(inputs/archive))

for p in inputs.iterdir():
 if p.is_file():p.chmod(0o444)
