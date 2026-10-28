#!/usr/bin/env python3
import pathlib,subprocess,os,json,hashlib,socket
assert socket.gethostname().startswith('spark')
p=pathlib.Path(__file__).resolve().parent
old=pathlib.Path('/home/crab/Projects/allocator-alternatives.ml7KlK6w')
mi=old/'mimalloc-2406cc5f3ab6d6e54fe560cdd66fa46eee775312'
base=pathlib.Path('/home/crab/Projects/AluminOS-mimalloc-v3-probe01/v2')
cc=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/llvm-19/bin/clang++')
assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']='/home/crab/Projects/AluminOS-cxx-arm/browser-base/host/usr/lib/aarch64-linux-gnu'
commands=[]
def run(args,log):
 commands.append(list(map(str,args)));(p/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
 subprocess.run(commands[-1],cwd=p,stdout=log,stderr=log,check=True)
with (p/'build.log').open('w') as log:
 run([cc,'-x','c','-O2','-march=armv8-a','-mno-outline-atomics','-DNDEBUG','-DMI_STATIC_LIB','-DMI_DEBUG=0','-DMI_SECURE=0','-I'+str(mi/'include'),'-I'+str(mi),'-c',p/'probe.c','-o',p/'cache.o'],log)
 run([cc,'-O2','-march=armv8-a','-mno-outline-atomics','-std=c++23','-pthread','-I'+str(old/'include'),'-I'+str(mi/'include'),p/'matrix.cpp',p/'cache.o','-o',p/'cache'],log)
with (p/'samples.txt').open('w') as log:
 for index,(mib,burst,inside) in enumerate((m,b,i) for m in [1,16,128,512] for b in [0,1] for i in [0,1]):
  for name,exe in ([('baseline',base),('cache',p/'cache')] if index%2==0 else [('cache',p/'cache'),('baseline',base)]):
   log.write(json.dumps({'version':name,'mib':mib,'burst':burst,'inside':inside})+'\n');log.flush()
   run(['timeout','25','taskset','-c','5',exe,'2',str(mib),str(burst),str(inside)],log)
(p/'hashes.json').write_text(json.dumps({str(f):hashlib.sha256(f.read_bytes()).hexdigest() for f in [p/'probe.c',p/'matrix.cpp',p/'run-probe.py',p/'cache',base]},indent=2)+'\n')
