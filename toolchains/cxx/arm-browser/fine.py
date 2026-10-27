#!/usr/bin/env python3
"""Spark1: bounded ARM fine-section libc refresh and actual parent link replay."""
import hashlib,json,os,shlex,shutil,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-13c3'
here=Path(__file__).resolve().parent;root=Path.home()/'Projects/AluminOS-cxx-arm';w=root/'browser-base';out=root/'refresh-04';out.mkdir()
llvm=w/'host/usr/lib/llvm-19/bin';os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
for k in ('CPATH','C_INCLUDE_PATH','CPLUS_INCLUDE_PATH','LIBRARY_PATH'):os.environ.pop(k,None)
def sha(p):
 with p.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
def run(n,args,cwd=None,check=True):
 args=list(map(str,args));save(n+'.command.json',dict(argv=args,cwd=str(cwd or out)))
 p=subprocess.run(args,cwd=cwd or out,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
 (out/(n+'.log')).write_text(p.stdout);(out/(n+'.status')).write_text(str(p.returncode)+'\n')
 if check and p.returncode:raise SystemExit(p.stdout)
 return p
script=(here/'build.py').read_text();ns={'hashlib':hashlib};exec(script[script.index('def members('):script.index('preserve=[]')],ns);members=ns['members']
base=root/'refresh-03/libc.a';dest=out/'libc.a';base_hash=sha(base);shutil.copyfile(base,dest)
commands=json.loads((here/'upstream-libc-commands.json').read_text())
names=['options_posix_generic_unistd.cpp.o','options_posix_generic_sys-stat.cpp.o','options_posix_generic_pthread.cpp.o','options_internal_generic_threads.cpp.o','options_posix_generic_fcntl.cpp.o','options_ansi_generic_stdio.cpp.o','options_ansi_generic_time.cpp.o','options_posix_generic_posix_stdio.cpp.o','options_ansi_generic_file-io.cpp.o','options_ansi_generic_stdlib.cpp.o','options_posix_generic_termios.cpp.o','options_posix_generic_posix-file-io.cpp.o']
objects=[];pins=[]
for name in names:
 row=next(c for c in commands if Path(c['output']).name==name)
 args=shlex.split(row['command'].replace('/home/crab/Projects/AluminOS-cxx-entry',str(w)));flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o','-MQ','-MF'):i+=2
  elif args[i]=='-MD':i+=1
  else:flags.append(args[i]);i+=1
 cwd=w/'build/aarch64-libc';src=(cwd/row['file']).resolve();pins.append(dict(source=str(src),sha256=sha(src)))
 obj=out/name;objects.append(obj)
 run('compile-'+name,[args[0],'-I'+str(here/'libc-include'),*flags,'-ffunction-sections','-fdata-sections','-c',src,'-o',obj],cwd)
run('archive',[llvm/'llvm-ar','rDs',dest,*objects]);a,b=members(base),members(dest)
assert [x[0] for x in a]==[x[0] for x in b];changed=[x[0] for x,y in zip(a,b) if x!=y];assert sorted(changed)==sorted(names)
assert sha(base)==base_hash
save('preservation.json',dict(base=str(base),base_sha256=base_hash,derivative_sha256=sha(dest),changed_members=changed));save('sources.json',pins)
parent='/home/crab/Projects/AluminOS-runs/run.YsPj6nXt/target/xtask/logs/run-1793088681819032920-2270259'
args=json.loads((here/'fine-evidence/parent-link.json').read_text());cmd=[Path.home()/'Projects/AluminOS-arm-entropy/toolchain/lib/rustlib/aarch64-unknown-linux-gnu/bin/rust-lld','-flavor','gnu','--error-limit=0','--Map='+str(out/'parent.map')]
for arg in args[3:]:
 if arg=='<1 object files omitted>':
  cmd.append(next((root/'parent-link').rglob('*.rcgu.o')));continue
 if arg.startswith(parent+'/browser-inputs/'):
  name=Path(arg).name;cmd.append(dest if name=='libc.a' else root/'parent-link/browser-inputs/allocator-bridge.o' if name=='allocator-bridge.o' else root/'inputs-03'/name);continue
 if arg.startswith('-T'+parent):arg='-T'+str(root/'parent-link'/arg[len('-T'+parent)+1:])
 elif arg.startswith(parent):arg=str(root/'parent-link'/arg[len(parent)+1:])
 if 'libaluminos_acpi' in str(arg):arg=str(next((root/'parent-link').rglob('libaluminos_acpi*.rlib')))
 if str(arg).endswith('/out/aluminos_kernel'):arg=str(out/'parent.elf')
 cmd.append(arg)
run('parent-link',cmd,check=False)
manifest=json.loads((root/'refresh-03/inputs-manifest.json').read_text())
for r in manifest:
 if r['name']=='libc.a':r.update(source=str(dest),base_source=str(base),base_sha256=base_hash,sha256=sha(dest))
save('inputs-manifest.json',manifest)
print(out)
