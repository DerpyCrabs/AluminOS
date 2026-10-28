#!/usr/bin/env python3
"""Isolated Spark2 full-LTO experiment. Never mutates archives."""
import hashlib,json,os,shlex,socket,subprocess
from pathlib import Path
assert socket.gethostname().split('.')[0]=='spark-a862','Spark2 only'
root=Path('/home/crab/Projects/AluminOS-closure15-normal01'); candidate=Path('/home/crab/Projects/AluminOS-os-runtime04');work=root/'work'
out=Path('/home/crab/Projects/AluminOS-libc-lto01');out.mkdir(exist_ok=False)
tools=work/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(work/'host/usr/lib/aarch64-linux-gnu')
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def save(n,x):(out/n).write_text(json.dumps(x,indent=2)+'\n')
pins={'clang++':'4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1','ld.lld':'450e6d6733bcabacc2c8b9687d2c1b1f9ad55371ac4a3729d2283f7de0624aa6'}
for n,h in pins.items():assert sha(tools/n)==h,n
save('tools.json',{n:{'path':str(tools/n),'sha256':sha(tools/n)} for n in ['clang++','ld.lld','llvm-nm','llvm-objdump','llvm-readelf']})
commands=[]
def run(name,args,cwd=out):
 rec={'name':name,'argv':list(map(str,args)),'cwd':str(cwd)};commands.append(rec);save('commands.json',commands)
 p=subprocess.run(rec['argv'],cwd=cwd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
 (out/(name+'.txt')).write_text(p.stdout);rec['status']=p.returncode;save('commands.json',commands);p.check_returncode();return p.stdout
rows=json.loads((work/'build/aarch64-libc/compile_commands.json').read_text());inputs=[];bc=[];base=[]
for relative in ['options/internal/generic/allocator.cpp','options/ansi/generic/stdlib.cpp','options/internal/generic/global-config.cpp']:
 row=[r for r in rows if r['file'].endswith('/'+relative)];assert len(row)==1;row=row[0]
 args=shlex.split(row['command']);assert sha(Path(args[0]))==pins['clang++'];flags=[];i=1
 while i<len(args):
  if args[i] in ('-c','-o','-MQ','-MF','-MT'):i+=2
  elif args[i] in ('-MD','-MMD'):i+=1
  else:flags.append(args[i]);i+=1
 for flag in ['-march=armv8-a','-mtp=el1','-mno-strict-align']:assert flag in flags
 src=candidate/'source'/relative;original=(Path(row['directory'])/row['file']).resolve();stem=relative.replace('/','_');target=out/(stem+'.bc')
 inputs.append({'source':str(src),'sha256':sha(src),'original_row':row,'baseline_object':str(candidate/'objects'/(stem+'.o'))})
 common=[args[0],'-I'+str(candidate/'recipe'),'-I'+str(original.parent),*flags]
 run('compile-'+stem,[*common,'-flto=full','-MD','-MF',str(target)+'.d','-c',src,'-o',target],row['directory']);bc.append(target)
 base.append(candidate/'objects'/(stem+'.o'))
save('inputs.json',inputs)
for mode,objects in [('baseline',base),('lto',bc)]:
 run(mode+'-link',[tools/'ld.lld','-r','--lto-O3','--threads=2',*objects,'-o',out/(mode+'.o')])
 run(mode+'-symbols',[tools/'llvm-nm','--defined-only','--extern-only','--format=posix',out/(mode+'.o')])
 run(mode+'-sections',[tools/'llvm-readelf','-SW',out/(mode+'.o')])
 run(mode+'-relocations',[tools/'llvm-readelf','-rW',out/(mode+'.o')])
 run(mode+'-disassembly',[tools/'llvm-objdump','-dr','--demangle',out/(mode+'.o')])
def symbols(n):return {tuple(l.split()[:2]) for l in (out/(n+'-symbols.txt')).read_text().splitlines()}
a,b=symbols('baseline'),symbols('lto');save('export-delta.json',{'missing':sorted(a-b),'added':sorted(b-a)})
save('artifacts.json',{p.name:sha(p) for p in out.iterdir() if p.is_file()})
print(out)
