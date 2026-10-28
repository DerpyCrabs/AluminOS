#!/usr/bin/env python3
"""Run on Spark1 only; serial pinned builds and alternating allocator cells."""
import pathlib,hashlib,subprocess,os,json,socket,time
p=pathlib.Path(__file__).resolve().parent
assert socket.gethostname().startswith('spark')
cc=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++')
assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']='/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu'
old=pathlib.Path('/home/crab/Projects/allocator-alternatives.ml7KlK6w')
roots={'v2':old/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312','v3':pathlib.Path('/home/crab/Projects/AluminOS-mimalloc-v3-probe01')/'mimalloc-b18ab4eef383f655e760881b02eff8af02800879'}
assert hashlib.sha256((pathlib.Path('/home/crab/Projects/AluminOS-mimalloc-v3-probe01')/'mimalloc-v3.6.0.tar.gz').read_bytes()).hexdigest()=='05b45988f07a940831ad156f10b0aeb84805b1f030004488939efe08f718b4c7'
commands=[]
def run(argv,log):
 commands.append({'argv':list(map(str,argv)),'time_ns':time.time_ns()});(p/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
 subprocess.run(list(map(str,argv)),cwd=p,stdout=log,stderr=log,check=True)
with (p/'build.log').open('w') as log:
 for version,root in roots.items():
  run([cc,'-x','c','-O2','-march=armv8-a','-mno-outline-atomics','-DNDEBUG','-DMI_STATIC_LIB','-DMI_DEBUG=0','-DMI_SECURE=0','-DMI_STAT=0','-DMI_STATS=0','-I'+str(root/'include'),'-c',root/'src/static.c','-o',p/(version+'.o')],log)
  run([cc,'-O2','-march=armv8-a','-mno-outline-atomics','-std=c++23','-pthread','-I'+str(old/'include'),'-I'+str(root/'include'),p/'matrix.cpp',p/(version+'.o'),'-o',p/version],log)
with (p/'samples.txt').open('w') as log:
 for index,(mib,burst,inside) in enumerate((m,b,i) for m in [1,16,128,512] for b in [0,1] for i in [0,1]):
  for v in (['v2','v3'] if index%2==0 else ['v3','v2']):
   log.write(json.dumps({'version':v,'mib':mib,'burst':burst,'inside':inside})+'\n');log.flush()
   run(['timeout','25','taskset','-c','5',p/v,'2',str(mib),str(burst),str(inside)],log)
(p/'hashes.json').write_text(json.dumps({f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in [p/'matrix.cpp',p/'run-spark.py',p/'v2',p/'v3',p/'v2.o',p/'v3.o']},indent=2)+'\n')
