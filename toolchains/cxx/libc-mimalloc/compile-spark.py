#!/usr/bin/env python3
"""Compile-only on Spark2 from accepted allocator.cpp flags, serial jobs."""
import pathlib,sys,json,shlex,subprocess,hashlib
root=pathlib.Path(sys.argv[1]).resolve();prepared=pathlib.Path(sys.argv[2]).resolve();out=pathlib.Path(sys.argv[3]).resolve();out.mkdir(exist_ok=False)
cdb=root/'work/build/aarch64-libc/compile_commands.json'
entry=next(x for x in json.loads(cdb.read_text()) if x['file'].endswith('/allocator.cpp'))
args=shlex.split(entry['command']);cc=args[0]
assert hashlib.sha256(pathlib.Path(cc).read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
base=[];i=1
while i<len(args):
 a=args[i]
 if a in ('-MD','-c'):i+=1;continue
 if a in ('-MQ','-MF','-o'):i+=2;continue
 if a==entry['file']:i+=1;continue
 base.append(a);i+=1
source=prepared/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
extra=['-I'+str(source/'include'),'-I'+str(root/'work/accepted-allocator-overlay/include'),'-DMI_STATIC_LIB','-DNDEBUG','-DMI_DEBUG=0','-DMI_SECURE=0','-DMI_USE_BUILTIN_THREAD_POINTER=0']
commands=[]
for src,name,c in [(source/'src/static.c','mimalloc.o',True),(pathlib.Path(__file__).with_name('native-smoke.cpp').resolve(),'native-smoke.o',False)]:
 flags=[a for a in base if not(c and (a.startswith('-std=') or a in ('-fno-rtti','-fno-exceptions','-nostdinc++','-Wno-vla-cxx-extension')))]
 if c:flags+=['-x','c','-std=c11']
 command=[cc,*flags,*extra,'-o',str(out/name),'-c',str(src)];commands.append(command)
 with (out/(name+'.log')).open('w') as log:
  p=subprocess.run(command,cwd=entry['directory'],stdout=log,stderr=subprocess.STDOUT)
 if p.returncode:(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n');sys.exit(p.returncode)
(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
(out/'provenance.json').write_text(json.dumps({'cdb_entry':entry,'compiler_sha256':hashlib.sha256(pathlib.Path(cc).read_bytes()).hexdigest(),'objects':{p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in out.glob('*.o')}},indent=2)+'\n')
