"""Rebuild the pinned native libc/bridge with the existing capacity-aware frg fix.

Original SDK archives and headers remain immutable. Every compiler-selected
consumer is rebuilt; an unpatched control must reproduce its original code.
All generated source, dependency records and objects belong in target/.
"""
import concurrent.futures
import hashlib
import json
import os
import platform
from pathlib import Path
import shlex
import shutil
import subprocess
from current import native_allocator
from current.target import architecture

ROOT = Path(__file__).resolve().parents[2]
PATCH = ROOT/'toolchains/cxx/libc-frg/reactivation.patch'
TEST = ROOT/'toolchains/cxx/libc-frg/reactivation.cpp'
def recipe(entry, member):
    database = Path(entry)/f'build/{architecture()}-libc/compile_commands.json'
    rows = [r for r in json.loads(database.read_text())
            if r.get('output') == 'libc.a.p/'+member]
    if len(rows) != 1:
        raise ValueError('missing or ambiguous current libc recipe: '+member)
    row = rows[0]
    if Path(row['directory']).resolve() != database.parent.resolve():
        raise ValueError('unexpected libc build directory')
    return row.get('arguments') or shlex.split(row['command'])


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def flags(argv):
    result=[]; i=1
    while i<len(argv):
        if argv[i] in ('-o','-c','-MF','-MT','-MQ'):i+=2
        elif argv[i] in ('-MD','-MMD'):i+=1
        else:result.append(argv[i]);i+=1
    return result

def derive(entry, archive, bridge, work):
    entry,archive,bridge,work=map(lambda p:Path(p).resolve(),(entry,archive,bridge,work))
    database=entry/f'build/{architecture()}-libc/compile_commands.json'
    cwd=database.parent
    frg=entry/'native-source/mlibc/subprojects/frigg/include'
    original=frg/'frg/sharded_slab.hpp'
    compiler=entry/'host/usr/lib/llvm-19/bin/clang++'
    ar=compiler.with_name('llvm-ar');objcopy=compiler.with_name('llvm-objcopy')
    tracked=[Path(__file__),Path(native_allocator.__file__),PATCH,TEST,database,compiler,ar,objcopy,archive,bridge]
    identity={str(p):sha(p) for p in tracked}
    manifest=work/'manifest.json'
    if manifest.is_file():
        old=json.loads(manifest.read_text())
        if old['identity']==identity and all(Path(p).is_file() and sha(p)==h for p,h in old['dependencies'].items()) and all(sha(work/n)==h for n,h in old['outputs'].items()):
            return work/'libc.a',work/'allocator-bridge.o',manifest
    work.mkdir(parents=True,exist_ok=True)
    overlay=work/'include/frg';overlay.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(original,overlay/'sharded_slab.hpp')
    allocator_header=entry/'native-source/mlibc/options/internal/include/mlibc/allocator.hpp'
    header_overlay=work/'include/mlibc/allocator.hpp'
    header_overlay.parent.mkdir(exist_ok=True)
    header_overlay.write_text(native_allocator.header(allocator_header.read_text()))
    allocator_source=entry/'native-source/mlibc/options/internal/generic/allocator.cpp'
    aligned_source=work/'allocator.cpp'
    aligned_source.write_text(native_allocator.source(allocator_source.read_text()))
    env=dict(os.environ,LD_LIBRARY_PATH=str(entry/('host/usr/lib/'+platform.machine()+'-linux-gnu')))
    for key in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):env.pop(key,None)
    def run(label,args,directory=cwd):
        args=list(map(str,args))
        (work/(label+'.command.json')).write_text(json.dumps(dict(argv=args,cwd=str(directory)),indent=2)+'\n')
        r=subprocess.run(args,cwd=directory,env=env,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
        (work/(label+'.log')).write_bytes(r.stdout)
        if r.returncode:raise RuntimeError(f'{label}: {r.stdout.decode(errors="replace")[-3000:]}')
        return r.stdout
    run('patch',['patch','--fuzz=0',overlay/'sharded_slab.hpp',PATCH])
    # Same actual pool tests as the accepted ARM fix, compiled for the build host.
    results=[]
    for version in ('control','corrected'):
        binary=work/('test-'+version)
        includes=[] if version=='control' else ['-I'+str(work/'include')]
        run('test-build-'+version,[compiler,'-std=c++23','-O2','-pthread',*includes,'-I'+str(frg),TEST,'-o',binary])
        for mode in ('owner','remote','mixed3-4','mixed4-3','16384'):
            r=subprocess.run([str(binary),mode],env=env,capture_output=True,text=True)
            expected=1 if version=='control' and mode!='16384' else 0
            results.append(dict(version=version,mode=mode,status=r.returncode,expected=expected,stdout=r.stdout,stderr=r.stderr))
            (work/'regressions.json').write_text(json.dumps(results,indent=2)+'\n')
            if r.returncode!=expected:raise RuntimeError('frg reactivation regression failed')
    plans=[]
    for row in json.loads(database.read_text()):
        if not row['output'].startswith('libc.a.p/'):continue
        name=Path(row['output']).name
        argv=recipe(entry, name)
        source=Path(argv[argv.index('-c')+1])
        plans.append((name,argv[0],flags(argv),source))
    bridge_source=ROOT/'personality/libc/runtime/bridge/allocator.cpp'
    argv=recipe(entry, 'options_internal_generic_allocator.cpp.o')
    plans.append(('allocator-bridge.o',argv[0],flags(argv),bridge_source))
    def dependencies(path):
        text=path.read_text().replace('\\\n',' ')
        return [(cwd/p).resolve() for p in shlex.split(text.split(':',1)[1])]
    def scan(plan):
        name,cc,options,source=plan; dep=work/(name+'.scan.d')
        run('scan-'+name,[cc,*options,'-M','-MF',dep,'-MT',name,source])
        deps=dependencies(dep)
        return plan,deps,original in deps
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool: scans=list(pool.map(scan,plans))
    selected=[p for p,d,uses in scans if uses]
    if not any(p[0]=='options_internal_generic_allocator.cpp.o' for p in selected) or not any(p[0]=='allocator-bridge.o' for p in selected):
        raise RuntimeError('incomplete allocator consumer selection')
    (work/'consumers.json').write_text(json.dumps([p[0] for p in selected],indent=2)+'\n')
    def compile_one(plan):
        name,cc,options,source=plan
        if f'--target={architecture()}-unknown-aluminos' not in options:raise RuntimeError('non-native compiler recipe')
        control=work/(name+'.control'); candidate=work/name
        run('control-'+name,[cc,*options,'-c',source,'-o',control])
        base=work/(name+'.original')
        base.write_bytes(bridge.read_bytes() if name=='allocator-bridge.o' else run('extract-'+name,[ar,'p',archive,name]))
        # Output/debug paths can differ. Verify every non-debug byte, including
        # symbols and relocations, before accepting this source/recipe as control.
        for path in (control,base):run('strip-'+path.name,[objcopy,'--strip-debug',path,str(path)+'.stripped'])
        if Path(str(control)+'.stripped').read_bytes()!=Path(str(base)+'.stripped').read_bytes():
            raise RuntimeError('unpatched compiler control differs from frozen member: '+name)
        run('corrected-'+name,[cc,'-I'+str(work/'include'),*options,'-MD','-MF',work/(name+'.d'),'-c',aligned_source if name=='options_internal_generic_allocator.cpp.o' else source,'-o',candidate])
        return candidate
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool: objects=list(pool.map(compile_one,selected))
    destination=work/'libc.a';shutil.copyfile(archive,destination);destination.chmod(0o644)
    names=run('members-before',[ar,'t',archive]).splitlines()
    run('archive',[ar,'rDs',destination,*[p for p in objects if p.name!='allocator-bridge.o']])
    if run('members-after',[ar,'t',destination]).splitlines()!=names:raise RuntimeError('archive member topology changed')
    selected_names={p.name.encode() for p in objects}
    # Unselected members must be byte-identical, not just have the same names.
    for name in names:
        if name not in selected_names:
            before=subprocess.check_output([str(ar),'p',str(archive),name.decode()],env=env)
            after=subprocess.check_output([str(ar),'p',str(destination),name.decode()],env=env)
            if before!=after:raise RuntimeError('unselected archive member changed')
    deps={str(p):sha(p) for _,paths,_ in scans for p in paths}
    outputs={n:sha(work/n) for n in ('libc.a','allocator-bridge.o','include/mlibc/allocator.hpp','include/frg/sharded_slab.hpp')}
    manifest.write_text(json.dumps(dict(identity=identity,dependencies=deps,outputs=outputs,consumers=[p[0] for p in selected]),indent=2)+'\n')
    return destination,work/'allocator-bridge.o',manifest

def apply(records, entry):
    rows=[dict(r) for r in records]
    by_name={r['name']:r for r in rows}
    for name in ('libc.a','allocator-bridge.o'):
        if sha(by_name[name]['source'])!=by_name[name]['sha256']:raise RuntimeError('unverified base allocator input')
    work=ROOT/'target/cxx-frg-reactivation'/by_name['libc.a']['sha256']
    archive,bridge,proof=derive(entry,by_name['libc.a']['source'],by_name['allocator-bridge.o']['source'],work)
    for name,path in [('libc.a',archive),('allocator-bridge.o',bridge)]:
        row=by_name[name]
        row.update(reactivation_base_source=row['source'],reactivation_base_sha256=row['sha256'],source=str(path),sha256=sha(path))
    return rows,proof
