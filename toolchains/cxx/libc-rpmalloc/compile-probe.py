#!/usr/bin/env python3
"""Compile the private native port with pinned accepted C/C++ ABI flags on Spark2."""
import pathlib,subprocess,json,shlex,hashlib,os,socket
assert socket.gethostname().split('.')[0]=='spark-a862'
p=pathlib.Path(__file__).resolve().parent
work=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
db=work/'build/aarch64-libc/compile_commands.json'
r=[r for r in json.loads(db.read_text()) if r['file'].endswith('/options/internal/generic/allocator.cpp')];assert len(r)==1;r=r[0]
a=r.get('arguments') or shlex.split(r['command']);cc=pathlib.Path(a[0]);assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']=str(work/'host/usr/lib/aarch64-linux-gnu')
flags=[];i=1
while i<len(a):
 if a[i] in ['-c','-o','-MQ','-MF','-MT']:i+=2
 elif a[i] in ['-MD','-MMD']:i+=1
 else:flags.append(a[i]);i+=1
assert '-mno-strict-align' in flags and '-mstrict-align' not in flags
prepared=p/'prepared';subprocess.run(['python3',str(p/'prepare.py'),str(p/'rpmalloc-2.0.1.tar.gz'),str(prepared)],check=True)
root=prepared/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
macros=json.loads((p/'bootstrap-defines.json').read_text());commands=[]
with (p/'build.log').open('w') as log:
 for name,src,is_c in [('rpmalloc',root/'rpmalloc.c',True),('native',p/'native.c',True),('bootstrap-services',p/'bootstrap-services.cpp',False)]:
  f=flags[:]
  if is_c:f=[v for v in f if not(v.startswith('-std=') or v in ['-fno-rtti','-fno-exceptions','-nostdinc++','-Wno-vla-cxx-extension'])]+['-x','c','-std=c11']
  extra=['-I'+str(root),'-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-DENABLE_DECOMMIT=0','-DNDEBUG']
  if name=='rpmalloc':extra+=['-D'+k+'='+v for k,v in macros.items()]
  args=[str(cc),*f,*extra,'-ffunction-sections','-fdata-sections','-c',str(src),'-o',str(p/(name+'.o'))]
  commands.append(dict(argv=args,cwd=r['directory']));(p/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
  subprocess.run(args,cwd=r['directory'],stdout=log,stderr=log,check=True)
with (p/'undefined-symbols.txt').open('w') as out:subprocess.run([str(work/'host/usr/lib/llvm-19/bin/llvm-nm'),'-u',*[str(p/(n+'.o')) for n in ['rpmalloc','native','bootstrap-services']]],stdout=out,check=True)
(p/'hashes.json').write_text(json.dumps({f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in p.iterdir() if f.is_file()},indent=2)+'\n')
