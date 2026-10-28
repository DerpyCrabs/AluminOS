#!/usr/bin/env python3
"""Serial compile-only: no accepted input/archive modified."""
import pathlib,sys,json,shlex,subprocess,hashlib
root=pathlib.Path(sys.argv[1]).resolve();port=pathlib.Path(sys.argv[2]).resolve();out=pathlib.Path(sys.argv[3]).resolve();assert not out.exists();out.mkdir()
here=pathlib.Path(__file__).resolve().parent;header=here/'prepared/include';assert (header/'mlibc/allocator.hpp').exists()
cdb=json.loads((root/'work/build/aarch64-libc/compile_commands.json').read_text())
base_entry=next(e for e in cdb if e['file'].endswith('/allocator.cpp'))
source=port/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
entries=[(e,pathlib.Path(e['directory'])/e['file'],pathlib.Path(e['output']).name,False) for e in cdb if e['file'].endswith(('/generic/stdlib.cpp','/internal/generic/threads.cpp','/generic/allocator.cpp'))]
entries += [(base_entry,here/name,name+'.o',False) for name in ('initialize.cpp','bootstrap-services.cpp')]
entries += [(base_entry,source/'src/static.c','mimalloc.o',True)]
commands=[]
for entry,src,name,c in entries:
 args=shlex.split(entry['command']);cc=args[0];assert hashlib.sha256(pathlib.Path(cc).read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
 flags=[];i=1
 while i<len(args):
  a=args[i]
  if a in ('-MD','-c'):i+=1;continue
  if a in ('-MQ','-MF','-o'):i+=2;continue
  if a==entry['file']:i+=1;continue
  if c and (a.startswith('-std=') or a in ('-fno-rtti','-fno-exceptions','-nostdinc++','-Wno-vla-cxx-extension')):i+=1;continue
  flags.append(a);i+=1
 extra=[]
 if len(sys.argv)>4 and sys.argv[4]=='--diagnostic' and src.name in ('initialize.cpp','bootstrap-services.cpp'):extra=['-DALUMINOS_MIMALLOC_DIAGNOSTIC=1']
 if c:
  extra=['-x','c','-std=c11','-DMI_STATIC_LIB','-DNDEBUG','-DMI_DEBUG=0','-DMI_SECURE=0','-DMI_USE_BUILTIN_THREAD_POINTER=0']+['-D'+a+'='+b for a,b in json.loads((here/'bootstrap-defines.json').read_text()).items()]
 command=[cc,'-I'+str(header),'-I'+str(source/'include'),*flags,*extra,'-o',str(out/name),'-c',str(src.resolve())];commands.append(command)
 with (out/(name+'.log')).open('w') as log:p=subprocess.run(command,cwd=entry['directory'],stdout=log,stderr=subprocess.STDOUT)
 (out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
 if p.returncode:sys.exit(p.returncode)
(out/'object-hashes.json').write_text(json.dumps({p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in out.glob('*.o')},indent=2)+'\n')
