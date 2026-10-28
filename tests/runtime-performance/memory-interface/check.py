#!/usr/bin/env python3
"""Spark2: exact native C/C++ headers/ABI, compact IR checks. No engine rebuild."""
import hashlib,json,os,pathlib,shlex,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
root=pathlib.Path(sys.argv[1]).resolve();out=pathlib.Path(sys.argv[2]).resolve();out.mkdir()
w=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
db=w/'build/aarch64-browser/compile_commands.json';r=json.loads(db.read_text())[0]
a=r.get('arguments') or shlex.split(r['command']);cc=pathlib.Path(a[0]);assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
flags=[];i=1
while i<len(a):
    if a[i] in ('-c','-o','-MF','-MT','-MQ'):i+=2
    elif a[i] in ('-MD','-MMD') or a[i]==r['file']:i+=1
    else:flags.append(a[i]);i+=1
result={}
for language in ('c','cpp'):
    source=root/('tests/runtime-performance/memory-interface/calls.'+language)
    f=flags[:]
    if language=='c':f=[x for x in f if not x.startswith('-std=') and x not in ('-nostdinc++','-fno-exceptions')]+['-x','c','-std=c11','-Wno-missing-prototypes']
    for mode,extra in [('baseline',[]),('interface',['-DALUMINOS_MEMORY_BUILTINS=1','-I'+str(root/'toolchains/cxx/libc-memory-interface')]),('libc-excluded',['-DALUMINOS_MEMORY_BUILTINS=1','-D__MLIBC_BUILDING_MLIBC','-I'+str(root/'toolchains/cxx/libc-memory-interface')])]:
        name=language+'-'+mode;ir=out/(name+'.ll');obj=out/(name+'.o')
        common=[str(cc),*f,*extra,str(source)]
        for suffix,args in [('ir',['-S','-emit-llvm','-o',str(ir)]),('obj',['-c','-o',str(obj)])]:
            with (out/(name+'-'+suffix+'.log')).open('w') as log:subprocess.run(common+args,cwd=r['directory'],stdout=log,stderr=log,check=True)
        text=ir.read_text();nm=subprocess.check_output([str(w/'host/usr/lib/llvm-19/bin/llvm-nm'),'--defined-only',str(obj)],text=True)
        assert not any(line.split()[-1] in ('memcpy','memmove','memset') for line in nm.splitlines()),nm
        result[name]={'ir_sha256':hashlib.sha256(ir.read_bytes()).hexdigest(),'object_sha256':hashlib.sha256(obj.read_bytes()).hexdigest(),'memory_intrinsic': 'call void @llvm.mem' in text,'defines_libc_symbols':False}
        assert not any(x in text for x in ('@__memcpy_chk','@__memmove_chk','@__memset_chk'))
        assert not any('__aluminos_memory_' in line for line in nm.splitlines()),nm
        assert result[name]['memory_intrinsic']==(mode=='interface'),name
driver=root/'tests/runtime-performance/memory-interface/driver.c'
subprocess.run([str(cc),'--driver-mode=gcc','-O2','-fno-builtin','-c',str(driver),'-o',str(out/'driver.o')],check=True)
subprocess.run([str(cc),'--driver-mode=gcc','-no-pie',str(out/'driver.o'),str(out/'c-interface.o'),str(out/'cpp-interface.o'),'-o',str(out/'check')],check=True)
execution=subprocess.check_output([str(out/'check')],text=True,timeout=20).strip()
(out/'execution.txt').write_text(execution+'\n')
(out/'result.json').write_text(json.dumps({'compiler_sha256':hashlib.sha256(cc.read_bytes()).hexdigest(),'database_sha256':hashlib.sha256(db.read_bytes()).hexdigest(),'results':result,'host_model':execution,'native_execution':False},indent=2)+'\n')
print(json.dumps(result))
