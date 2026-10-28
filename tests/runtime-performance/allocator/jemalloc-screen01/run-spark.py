#!/usr/bin/env python3
"""Private jemalloc/rpmalloc screening; run on Spark1 only, four build jobs."""
import hashlib,json,os,pathlib,socket,subprocess,time
assert socket.gethostname().startswith('spark-1')
p=pathlib.Path(__file__).resolve().parent
cc=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang')
assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
assert hashlib.sha256((p/'jemalloc-5.3.0.tar.bz2').read_bytes()).hexdigest()=='2db82d1e7119df3e71b7640219b6dfe84789bc0537983c3b7ac4f7189aecfeaa'
je=p/'jemalloc-5.3.0'
assert (je/'VERSION').read_text().strip()=='5.3.0-0-g54eaed1d8b56b1aa528be3bdd1877e59c56fa90c'
assert not (p/'commands.json').exists()
old=pathlib.Path('/home/crab/Projects/AluminOS-allocator-alternatives02')
rp=old/'rpmalloc-beef233c176b235587c0145f765e4316e5ca60d1/rpmalloc'
headers=pathlib.Path('/home/crab/Projects/allocator-alternatives.ml7KlK6w/include')
os.environ['LD_LIBRARY_PATH']='/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu'
flags=['-O2','-march=armv8-a','-mno-outline-atomics','-DNDEBUG']
commands=[]
def run(args,log,cwd=p,env=None):
    args=list(map(str,args));commands.append(dict(argv=args,cwd=str(cwd),environment=env,time_ns=time.time_ns()))
    (p/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
    subprocess.run(args,cwd=cwd,env=None if env is None else dict(os.environ,**env),stdout=log,stderr=log,check=True)
with (p/'build.log').open('w') as log:
    run([je/'configure','--with-jemalloc-prefix=aluminos_je_','--disable-shared','--enable-static','--disable-stats','--disable-prof','--disable-cxx'],log,je,dict(CC=str(cc),CXX=str(cc)+'++',CFLAGS=' '.join(flags),CXXFLAGS=' '.join(flags)))
    run(['make','-j4','build_lib_static'],log,je)
    run([cc,'-x','c',*flags,'-DENABLE_OVERRIDE=0','-DENABLE_PRELOAD=0','-DENABLE_STATISTICS=0','-c',rp/'rpmalloc.c','-o',p/'rp.o'],log)
    for variant,name,inc,objects in [(2,'rpmalloc',rp,[p/'rp.o']),(3,'jemalloc',je/'include',[je/'lib/libjemalloc.a'])]:
        run([str(cc)+'++',*flags,'-std=c++23','-pthread','-DALLOC_VARIANT='+str(variant),'-I'+str(headers),'-I'+str(inc),p/'matrix.cpp',*objects,'-ldl','-lm','-o',p/name],log)
with (p/'symbols.txt').open('w') as log:
    for name in ['rpmalloc','jemalloc']:run(['nm','--defined-only',p/name],log)
with (p/'samples.txt').open('w') as log:
    names=['rpmalloc','jemalloc']
    for index,(mib,burst,inside) in enumerate((m,b,i) for m in [1,16,128,512] for b in [0,1] for i in [0,1]):
        for name in names[index%2:]+names[:index%2]:
            log.write(json.dumps(dict(allocator=name,mib=mib,burst=burst,inside=inside))+'\n');log.flush()
            run(['timeout','25','taskset','-c','5',p/name,'2',str(mib),str(burst),str(inside)],log)
(p/'hashes.json').write_text(json.dumps({str(f.relative_to(p)):hashlib.sha256(f.read_bytes()).hexdigest() for f in [p/'matrix.cpp',p/'run-spark.py',p/'rpmalloc',p/'jemalloc',p/'rp.o',je/'lib/libjemalloc.a',je/'config.log',je/'include/jemalloc/jemalloc.h']},indent=2)+'\n')
