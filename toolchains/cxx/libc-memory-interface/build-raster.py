#!/usr/bin/env python3
"""Rebuild unchanged raster dependency against the OS memory header. Spark2 only."""
import ast,concurrent.futures,hashlib,json,os,pathlib,re,shlex,shutil,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
P=pathlib.Path
out=P(sys.argv[1]).absolute();identifier=sys.argv[2];assert re.fullmatch('[a-zA-Z0-9_-]+',identifier)
assert not out.exists();out.mkdir()
base=P('/home/crab/Projects/AluminOS-closure15-normal01');work=base/'work'
parent=P('/home/crab/Projects/AluminOS-rpmalloc-runtime01/trial-bundle')
sha=lambda p:hashlib.sha256(P(p).read_bytes()).hexdigest()
parent_sha='6919699127db6a27f4a432e5156a342668d1a96b05895f8b043c297200cee350'
assert sha(parent/'descriptor.json')==parent_sha
descriptor=json.loads((parent/'descriptor.json').read_text());assert descriptor['normal_ram']==1 and descriptor.get('arm_isa','armv8-a')=='armv8-a'
for row in descriptor['archives']+descriptor['evidence']+[descriptor['bridge'],descriptor['resources']]:assert sha(parent/row['name'])==row['sha256'],row['name']
recipe=out/'recipe';shutil.copytree(P(__file__).resolve().parent,recipe)
header=recipe/'string.h';header_sha=sha(header)
manifest=json.loads((parent/'preparation-manifest.json').read_text())
source_rows={p:h for p,h in manifest['files'].items() if p.startswith('work/native-source/skia/')};assert len(source_rows)>10000
for path,h in source_rows.items():assert sha(base/path)==h,path
build=work/'build/aarch64-skia-fonts';tools=work/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(work/'host/usr/lib/aarch64-linux-gnu');os.environ['PYTHONPATH']=str(work/'host/python')
archive='libskia-raster-fonts.a';assert sha(parent/archive)==sha(build/'libskia.a')
run=lambda args,**kw:subprocess.check_output(list(map(str,args)),text=True,**kw)
members=run([tools/'llvm-ar','t',parent/archive]).splitlines();assert len(members)==len(set(members))
commands=run([work/'host/python/bin/ninja','-t','commands','libskia.a'],cwd=build).splitlines()
records={};objects=out/'objects';objects.mkdir()
for command in commands:
    a=shlex.split(command)
    if '-c' not in a:continue
    assert '-o' in a and P(a[0]).name in ('c-driver','cxx-driver')
    driver=P(a[0]);tree=ast.parse(driver.read_text());assignment=next(n for n in tree.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name) and n.targets[0].id=='a')
    flags=ast.literal_eval(assignment.value);assert sha(flags[0])=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
    assert '-ffreestanding' in flags and '-mno-strict-align' in flags and '-march=armv8-a' in flags
    name=P(a[a.index('-o')+1]).name
    assert name in members and name not in records
    source=(build/a[a.index('-c')+1]).resolve();assert source.is_relative_to(work/'native-source/skia')
    args=flags+a[1:]
    for i,x in enumerate(args):
        if i and args[i-1]=='-o':args[i]=str(objects/name)
        if i and args[i-1]=='-MF':args[i]=str(objects/(name+'.d'))
    args+=['-DALUMINOS_MEMORY_BUILTINS=1','-I'+str(recipe)]
    records[name]={'argv':args,'cwd':str(build),'source':str(source),'source_sha256':sha(source),'driver_sha256':sha(driver)}
assert set(records)==set(members),(len(records),len(members))
def compile_one(name):
    record=records[name]
    with (objects/(name+'.log')).open('w') as log:subprocess.run(record['argv'],cwd=build,stdout=log,stderr=log,check=True)
    assert sha(record['source'])==record['source_sha256'];record['object_sha256']=sha(objects/name)
    return name
with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
    for count,future in enumerate(concurrent.futures.as_completed([pool.submit(compile_one,n) for n in members]),1):
        future.result()
        if count%100==0:print('compiled',count,'/',len(members),flush=True)
assert sha(header)==header_sha
for path,h in source_rows.items():assert sha(base/path)==h,path
bundle=out/'trial-bundle';shutil.copytree(parent,bundle);bundle.chmod(0o755)
(bundle/archive).chmod(0o644);(bundle/archive).unlink()
subprocess.run([str(tools/'llvm-ar'),'rcsD',str(bundle/archive),*[str(objects/n) for n in members]],check=True)
assert run([tools/'llvm-ar','t',bundle/archive]).splitlines()==members
for row in descriptor['archives']:
    if row['name']!=archive:assert sha(bundle/row['name'])==row['sha256']
assert sha(bundle/'allocator-bridge.o')==descriptor['bridge']['sha256']
def write(name,value):
    p=bundle/name
    if p.exists():p.chmod(0o644)
    p.write_text(json.dumps(value,indent=2)+'\n')
report={'parent_descriptor_sha256':parent_sha,'header_sha256':header_sha,'recipe_sha256':sha(recipe/'build-raster.py'),'jobs':4,'changed_archive':archive,'unchanged_archive_count':len(descriptor['archives'])-1,'ladybird_sources_modified':False,'prepared_skia_files_verified':len(source_rows),'source_manifest_sha256':sha(parent/'preparation-manifest.json'),'compiler_sha256':sha(tools/'clang++'),'compile_commands':records,'native_execution':False,'accepted':False}
write('memory-interface-manifest.json',report);shutil.copyfile(header,bundle/'memory-interface.h')
manifest=json.loads((bundle/'archive-manifest.json').read_text());manifest['directory']=str(bundle)
for row in manifest['archives']:row.update(source=str(bundle/row['name']),sha256=sha(bundle/row['name']))
write('archive-manifest.json',manifest)
old=json.loads((parent/'audit-summary.json').read_text());shutil.copyfile(parent/'audit-summary.json',bundle/'memory-parent-audit-summary.json')
audit={'complete':False,'accepted':False,'normal_ram':'1','failures':[],'uncovered':old['uncovered']+[{'reason':'OS memory interface raster rebuild has separately recorded commands/source pins; native rendering/performance acceptance remains separate.'}],'provenance':{'policy':json.loads((bundle/'build-policy.json').read_text()),'manifest_sha256':sha(bundle/'archive-manifest.json')},'parent_audit_sha256':sha(parent/'audit-summary.json')}
write('audit-summary.json',audit)
def record(name):return {'name':name,'sha256':sha(bundle/name),'bytes':(bundle/name).stat().st_size}
descriptor.update(id=identifier,packager_sha256=sha(recipe/'build-raster.py'),memory_interface=True,diagnostic_profile=False)
descriptor['archives']=[record(r['name']) for r in descriptor['archives']]
descriptor['evidence']=[record(r['name']) for r in descriptor['evidence']]+[record(n) for n in ('memory-interface-manifest.json','memory-interface.h','memory-parent-audit-summary.json')]
write('descriptor.json',descriptor)
for p in bundle.iterdir():p.chmod(0o444)
bundle.chmod(0o555)
print(identifier+'@'+sha(bundle/'descriptor.json'),flush=True)
