#!/usr/bin/env python3
"""Private allocator screening on Spark1; no public malloc interposition."""
import pathlib,subprocess,os,json,hashlib,socket,tarfile,time
assert socket.gethostname().startswith('spark')
p=pathlib.Path(__file__).resolve().parent
cc=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++')
assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']='/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu'
old=pathlib.Path('/home/crab/Projects/allocator-alternatives.ml7KlK6w')
mi=old/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
sn=p/'snmalloc-f126f1c94d624976d57568d2c6c8a80bc66549bc'
rp=p/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1'
for name,digest in [('snmalloc-0.7.6.tar.gz','66aaf04e41985e56c29c5919a4dcccde61eb7fd1495b08c1c0a6d2e1f9823094'),('rpmalloc-2.0.1.tar.gz','085182699f556b8aa303bd99592e21a04e4348b36ff30045bb694cc7ff151410')]:
 assert hashlib.sha256((p/name).read_bytes()).hexdigest()==digest
 with tarfile.open(p/name) as t:t.extractall(p,filter='data')
commands=[]
def run(args,log):
 args=list(map(str,args));commands.append(dict(argv=args,time_ns=time.time_ns()));(p/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
 subprocess.run(args,cwd=p,stdout=log,stderr=log,check=True)
flags=['-O2','-march=armv8-a','-mno-outline-atomics','-DNDEBUG']
with (p/'build.log').open('w') as log:
 run([cc,'-x','c',*flags,'-DMI_STATIC_LIB','-DMI_DEBUG=0','-DMI_SECURE=0','-I'+str(mi/'include'),'-c',mi/'src/static.c','-o',p/'mi.o'],log)
 run([cc,'-x','c',*flags,'-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-c',rp/'rpmalloc/rpmalloc.c','-o',p/'rp.o'],log)
 for variant,name,inc,obj in [(0,'mimalloc',mi/'include',[p/'mi.o']),(1,'snmalloc',sn/'src',[]),(2,'rpmalloc',rp/'rpmalloc',[p/'rp.o'])]:
  extra=['-DSNMALLOC_USE_WAIT_ON_ADDRESS=1','-DSNMALLOC_HAS_LINUX_FUTEX_H','-DSNMALLOC_HAS_LINUX_RANDOM_H'] if variant==1 else []
  run([cc,*flags,*extra,'-std=c++23','-pthread','-DALLOC_VARIANT='+str(variant),'-I'+str(old/'include'),'-I'+str(inc),p/'matrix.cpp',*obj,'-o',p/name],log)
with (p/'samples.txt').open('w') as log:
 names=['mimalloc','snmalloc','rpmalloc']
 for index,(mib,burst,inside) in enumerate((m,b,i) for m in [1,16,128,512] for b in [0,1] for i in [0,1]):
  order=names[index%3:]+names[:index%3]
  for name in order:
   log.write(json.dumps(dict(allocator=name,mib=mib,burst=burst,inside=inside))+'\n');log.flush()
   run(['timeout','25','taskset','-c','5',p/name,'2',str(mib),str(burst),str(inside)],log)
(p/'hashes.json').write_text(json.dumps({f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in [p/'matrix.cpp',p/'run-spark.py',*[p/n for n in names],p/'mi.o',p/'rp.o']},indent=2)+'\n')
