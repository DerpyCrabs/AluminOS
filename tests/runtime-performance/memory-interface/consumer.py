#!/usr/bin/env python3
"""Compile an unchanged actual consumer with/without the OS header overlay."""
import ast,hashlib,json,os,pathlib,re,shlex,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
root=pathlib.Path(sys.argv[1]).resolve();out=pathlib.Path(sys.argv[2]).resolve();out.mkdir()
w=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
r=next(r for r in json.loads((w/'build/aarch64-browser/compile_commands.json').read_text()) if r['file'].endswith('/LibJS/Bytecode/Interpreter.cpp'))
a=r.get('arguments') or shlex.split(r['command'])
if len(sys.argv)>3:
    assert sys.argv[3]=='skia'
    build=w/'build/aarch64-skia-fonts';os.environ['PYTHONPATH']=str(w/'host/python')
    command=subprocess.check_output([str(w/'host/python/bin/ninja'),'-t','commands','obj/src/core/core.SkOpts.o'],cwd=build,text=True).strip()
    args=shlex.split(command);driver=pathlib.Path(args[0])
    tree=ast.parse(driver.read_text());assignment=next(n for n in tree.body if isinstance(n,ast.Assign) and isinstance(n.targets[0],ast.Name) and n.targets[0].id=='a')
    a=ast.literal_eval(assignment.value)+args[1:]
    r={'directory':str(build),'file':str((build/args[args.index('-c')+1]).resolve())}
    (out/'driver-provenance.json').write_text(json.dumps({'driver_sha256':hashlib.sha256(driver.read_bytes()).hexdigest(),'ninja_command':command})+'\n')
cc=pathlib.Path(a[0]);assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
flags=[];i=1
while i<len(a):
    if a[i] in ('-o','-MF','-MT','-MQ'):i+=2
    elif a[i] in ('-MD','-MMD'):i+=1
    else:flags.append(a[i]);i+=1
sha=lambda p:hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
source_hash=sha(r['file']);result={}
for mode,extra in [('baseline',[]),('interface',['-DALUMINOS_MEMORY_BUILTINS=1','-I'+str(root/'toolchains/cxx/libc-memory-interface')])]:
    obj=out/(mode+'.o');cmd=[str(cc),*flags,*extra,'-o',str(obj)]
    (out/(mode+'-command.json')).write_text(json.dumps({'argv':cmd,'cwd':r['directory']})+'\n')
    with (out/(mode+'.log')).open('w') as log:subprocess.run(cmd,cwd=r['directory'],stdout=log,stderr=log,check=True)
    relocs=subprocess.check_output([str(w/'host/usr/lib/llvm-19/bin/llvm-readobj'),'--relocations',str(obj)],text=True)
    sizes=subprocess.check_output([str(w/'host/usr/lib/llvm-19/bin/llvm-size'),'-A',str(obj)],text=True)
    result[mode]={'object_sha256':sha(obj),'text_bytes':sum(int(l.split()[1]) for l in sizes.splitlines() if l.startswith('.text')),'direct_memory_calls':{name:len(re.findall(r'R_AARCH64_(?:CALL26|JUMP26) '+name+r' ',relocs)) for name in ('memcpy','memmove','memset')}}
assert source_hash==sha(r['file'])
report={'source':r['file'],'source_sha256':source_hash,'compiler_sha256':sha(cc),'header_sha256':sha(root/'toolchains/cxx/libc-memory-interface/string.h'),'results':result,'claim':'Code generation only; no native or benchmark execution'}
(out/'result.json').write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(report))
