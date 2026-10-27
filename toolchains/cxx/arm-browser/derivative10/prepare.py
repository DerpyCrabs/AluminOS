#!/usr/bin/env python3
"""Spark1 genuine pinned entry TU only; preserve all inputs09 other than entry."""
import hashlib,json,os,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent
root=Path.home()/'Projects/AluminOS-cxx-arm';base=root/'inputs-09';out=root/'refresh-10';out.mkdir()
source=out/'source';shutil.copytree(here/'source',source)
source_lock=json.loads((here/'source.lock.json').read_text())
assert all(hashlib.sha256((source/name).read_bytes()).hexdigest()==value for name,value in source_lock.items())
assert hashlib.sha256((base/'inputs-manifest.json').read_bytes()).hexdigest()=='7ebd6b2faea967542db2978762157931db60f33689d4c6ca429e37892acf1ab4'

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
assert sha(llvm/'clang++')=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
assert sha(root/'refresh-03/compile-entry.command.json')=='163d69d48395e5c0bd0a1f3032b965719316411f4b4de232868f3b5c90de3e62'
args=json.loads((root/'refresh-03/compile-entry.command.json').read_text())
args=[str(source/'entry.cpp') if a.endswith('/entry.cpp') else str(out/'entry.o') if a.endswith('/entry.o') else a for a in args]
args[1:1]=['-MD','-MF',str(out/'entry.d')]
run('compiler-version',[str(llvm/'clang++'),'--version'])
run('compile-entry',args)
run('header',[str(llvm/'llvm-readelf'),'-h',str(out/'entry.o')]);assert 'AArch64' in (out/'header.log').read_text()
run('symbols',[str(llvm/'llvm-nm'),'--defined-only',str(out/'entry.o')]);assert 'aluminos_browser_entry_v1_observe' in (out/'symbols.log').read_text()
archive='libaluminos-browser-entry.a';shutil.copyfile(base/archive,out/archive)
run('archive',[str(llvm/'llvm-ar'),'rDs',str(out/archive),str(out/'entry.o')])
run('members',[str(llvm/'llvm-ar'),'t',str(out/archive)]);assert (out/'members.log').read_text().splitlines()==['entry.o']
manifest=json.loads((base/'inputs-manifest.json').read_text());before={p.name:sha(p) for p in base.glob('*.a')}
assert len(manifest)==len(before)==len({row['name'] for row in manifest})==76
assert {row['name']:row['sha256'] for row in manifest}==before
inputs=root/'inputs-10';shutil.copytree(base,inputs);inputs.chmod(0o755)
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
old_member=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(base/archive),'entry.o'])
new_member=subprocess.check_output([str(llvm/'llvm-ar'),'p',str(inputs/archive),'entry.o'])
assert old_member!=new_member
save('preservation.json',dict(base=str(base),inputs=str(inputs),archive_count=76,unchanged_archives=75,changed_archives=changed,base_sha256=before[archive],sha256=sha(inputs/archive),members=['entry.o'],changed_members=['entry.o'],old_member_sha256=hashlib.sha256(old_member).hexdigest(),new_member_sha256=hashlib.sha256(new_member).hexdigest(),before=before,after={p.name:sha(p) for p in inputs.glob('*.a')}))
save('source-pins.json',dict(recipe=sha(Path(__file__)),entry_cpp=sha(source/'entry.cpp'),entry_h=sha(source/'entry.h'),compiler=sha(Path(args[0])),retained_command=sha(root/'refresh-03/compile-entry.command.json')))
save('inputs-manifest.json',manifest)
print(inputs,sha(inputs/archive))

for p in inputs.iterdir():
 if p.is_file():p.chmod(0o444)

inputs.chmod(0o555)
