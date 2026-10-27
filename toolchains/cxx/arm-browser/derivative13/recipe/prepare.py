#!/usr/bin/env python3
"""Spark1 only: consistent genuine ARM capacity-aware frg reactivation derivative."""
import concurrent.futures,hashlib,json,os,shlex,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent;recipe=here.parent
root=Path.home()/'Projects/AluminOS-cxx-arm';w=root/'browser-base';cwd=w/'build/aarch64-libc';base=root/'inputs-12';out=root/'refresh-13';out.mkdir()
source=out/'source';shutil.copytree(recipe/'source',source)
llvm=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(key,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(name,value):(out/name).write_text(json.dumps(value,indent=2)+'\n')
def run(name,args):
 args=list(map(str,args));save(name+'.command.json',dict(argv=args,cwd=str(cwd)))
 result=subprocess.run(args,cwd=cwd,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(name+'.log')).write_text(result.stdout);(out/(name+'.status')).write_text(str(result.returncode)+'\n')
 if result.returncode:raise RuntimeError(name+': '+result.stdout)
 return result.stdout
pins={'inputs-12/inputs-manifest.json':'3ae2e580bc2cbb7609c9852470e04e80931e291a23d6fbb10fd5a12b9dc9621c','recipe/upstream-libc-commands.json':'f329462752619ff433a3680ca78cd7d3bea480ff525aa4d964aef7d69261fb31','recipe/libc-commands.json':'62ebaeca1467fe8cdab709e4cf9cc6f39fc6c8ab799bc5de653f05a5f365246b','activation-01/arm-libc-command.json':'2d9fa53332b5d2106fbcd72031b0f225939671e4869443fc510b8aff64af65f4'}
assert all(sha(root/name)==digest for name,digest in pins.items())
assert sha(llvm/'clang++')=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
assert all(sha(source/name)==digest for name,digest in json.loads((here/'source.lock.json').read_text()).items())
rows=json.loads((root/'recipe/upstream-libc-commands.json').read_text())
custom={Path(row['output']).name:row for row in json.loads((root/'recipe/libc-commands.json').read_text())}
plans=[]
for index,row in enumerate(rows):
 name=Path(row['output']).name;row=custom.get(name,row)
 args=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)))
 flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o','-MQ','-MF','-MT'):i+=2
  elif args[i] in ('-MD','-MMD'):i+=1
  else:flags.append(args[i]);i+=1
 src=(cwd/row['file']).resolve()
 if name in custom:src=root/'recipe/libc-sysdeps'/Path(row['file']).name
 if name=='options_internal_generic_allocator.cpp.o':src=source/'allocator.cpp'
 assert src.is_file(),str(src)
 assert '-mtp=el1' in flags and '--target=aarch64-unknown-aluminos' in flags
 prefix=[args[0],'-I'+str(source/'include'),'-I'+str(root/'recipe/libc-include'),'-I'+str(root/'recipe/libc-sysdeps/include'),*flags,'-ffunction-sections','-fdata-sections','-fno-color-diagnostics']
 plans.append(dict(index=index,name=name,source=str(src),prefix=prefix))
def dep_paths(path):
 text=path.read_text().replace('\\\n',' ');items=shlex.split(text.split(':',1)[1])
 return [((cwd/p) if not Path(p).is_absolute() else Path(p)).resolve() for p in items]
def scan(plan):
 file=out/f"scan-{plan['index']:03}.d"
 run(f"scan-{plan['index']:03}",[*plan['prefix'],'-M','-MF',file,'-MT',plan['name'],plan['source']])
 dependencies=dep_paths(file)
 return dict(**{k:v for k,v in plan.items() if k!='prefix'},consumes_allocator=(source/'include/mlibc/allocator.hpp') in dependencies,consumes_frg=(source/'include/frg/sharded_slab.hpp') in dependencies)
# Dependency-only compiler passes still count towards the four-worker limit.
with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:scan_results=list(pool.map(scan,plans))
selected=[p for p,result in zip(plans,scan_results) if result['consumes_allocator'] or result['consumes_frg']]
assert any(p['name']=='options_internal_generic_allocator.cpp.o' for p in selected)
save('dependency-scan.json',scan_results);save('selected-consumers.json',[{k:v for k,v in p.items() if k!='prefix'} for p in selected])
def compile_one(plan):
 obj=out/plan['name'];dep=out/(plan['name']+'.d')
 run('compile-'+plan['name'],[*plan['prefix'],'-MD','-MF',dep,'-c',plan['source'],'-o',obj])
 return obj
with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:objects=list(pool.map(compile_one,selected))
bridge_args=json.loads((root/'activation-01/arm-libc-command.json').read_text());bridge_args=bridge_args[:bridge_args.index('-c')]
bridge_args[1:1]=['-I'+str(source/'include')]
assert '-mtp=el1' in bridge_args
for name,src in [('allocator-bridge.o','allocator-bridge.cpp'),('policy-witness.o','policy-witness.cpp')]:
 run('compile-'+name,[*bridge_args,'-MD','-MF',out/(name+'.d'),'-c',source/src,'-o',out/name])
 run('header-'+name,[llvm/'llvm-readelf','-h',out/name]);assert 'AArch64' in (out/('header-'+name+'.log')).read_text()
run('witness-disassembly',[llvm/'llvm-objdump','-dr','--demangle',out/'policy-witness.o'])
run('allocator-disassembly',[llvm/'llvm-objdump','-dr','--demangle',out/'options_internal_generic_allocator.cpp.o'])
assert 'ShardedSlabBasePolicy::map(unsigned long, unsigned long)' in (out/'witness-disassembly.log').read_text()
assert 'aluminos_libc_v1_AnonAllocateAligned' in (out/'allocator-disassembly.log').read_text()
assert 'AnonFree' in (out/'allocator-disassembly.log').read_text()
# Exact member hashing, retaining the established archive parser.
text=(root/'recipe/build.py').read_text();ns={'hashlib':hashlib};exec(text[text.index('def members('):text.index('preserve=[]')],ns);members=ns['members']
a=members(base/'libc.a');assert len({name for name,_ in a})==len(a)
assert all(obj.name in dict(a) for obj in objects)
dest=out/'libc.a';shutil.copyfile(base/'libc.a',dest);dest.chmod(0o644)
run('archive',[llvm/'llvm-ar','rDs',dest,*objects]);b=members(dest)
assert [name for name,_ in a]==[name for name,_ in b]
changed=[x[0] for x,y in zip(a,b) if x!=y];assert set(changed)<=set(obj.name for obj in objects)
assert 'options_internal_generic_allocator.cpp.o' in changed
all_inputs={}
for file in [*(out/(p['name']+'.d') for p in selected),out/'allocator-bridge.o.d',out/'policy-witness.o.d']:
 for p in dep_paths(file):all_inputs[str(p)]=sha(p)
save('compiler-selected-inputs.json',all_inputs)
before={p.name:sha(p) for p in base.glob('*.a')};rows=json.loads((base/'inputs-manifest.json').read_text())
assert len(rows)==len(before)==76 and {row['name']:row['sha256'] for row in rows}==before
inputs=root/'inputs-13';shutil.copytree(base,inputs);inputs.chmod(0o755)
for name in ('libc.a','allocator-bridge.o','inputs-manifest.json','link-inputs.txt'):(inputs/name).chmod(0o644)
shutil.copyfile(dest,inputs/'libc.a');shutil.copyfile(out/'allocator-bridge.o',inputs/'allocator-bridge.o')
for row in rows:
 if row['name']=='libc.a':row.update(source=str(dest),base_source=str(base/'libc.a'),base_sha256=before['libc.a'],sha256=sha(dest),bytes=dest.stat().st_size)
(inputs/'inputs-manifest.json').write_text(json.dumps(rows,indent=2)+'\n')
(inputs/'link-inputs.txt').write_text('\n'.join(str(inputs/row['name']) for row in rows)+'\n')
assert [p.name for p in inputs.glob('*.a') if sha(p)!=before[p.name]]==['libc.a']
assert all(sha(base/name)==digest for name,digest in before.items())
save('preservation.json',dict(base=str(base),inputs=str(inputs),scan_commands=len(plans),consumer_count=len(selected),rebuilt_members=[p.name for p in objects],changed_members=changed,before_members=dict(a),after_members=dict(b),changed_archives=['libc.a'],unchanged_archives=75,libc_sha256=sha(dest),bridge_sha256=sha(inputs/'allocator-bridge.o'),original_bridge_sha256=sha(base/'allocator-bridge.o'),runtime_header_sha256=sha(source/'include/aluminos/runtime-v1.h')))
save('source-pins.json',dict(recipe=sha(Path(__file__)),compiler=sha(llvm/'clang++'),commands=pins,source={str(p.relative_to(source)):sha(p) for p in source.rglob('*') if p.is_file()}));save('inputs-manifest.json',rows)
if (inputs/'provenance.json').exists():
 (inputs/'inputs12-provenance.json').write_bytes((inputs/'provenance.json').read_bytes());(inputs/'provenance.json').chmod(0o644)
(inputs/'provenance.json').write_text(json.dumps(dict(architecture='aarch64',derivative=13,base='inputs-12',manifest_sha256=sha(inputs/'inputs-manifest.json'),libc_sha256=sha(dest),gc_sha256=sha(inputs/'liblagom-gc.a'),allocator_bridge_sha256=sha(inputs/'allocator-bridge.o'),execution_claim=False),indent=2)+'\n')
for p in inputs.iterdir():
 if p.is_file():p.chmod(0o444)
inputs.chmod(0o555)
print(inputs,sha(dest),sha(inputs/'allocator-bridge.o'))
