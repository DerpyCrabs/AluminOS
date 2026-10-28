#!/usr/bin/env python3
"""Spark2 private archive and relocatable-link dependency evidence. No execution."""
import hashlib,json,os,pathlib,re,shlex,socket,subprocess,sys
assert socket.gethostname().split('.')[0]=='spark-a862'
p=pathlib.Path(__file__).resolve().parent
out=pathlib.Path(sys.argv[1]).resolve();assert not out.exists();out.mkdir()
w=pathlib.Path('/home/crab/Projects/AluminOS-closure15-normal01/work')
db=w/'build/aarch64-libc/compile_commands.json'
r=[r for r in json.loads(db.read_text()) if r['file'].endswith('/options/internal/generic/allocator.cpp')];assert len(r)==1;r=r[0]
a=r.get('arguments') or shlex.split(r['command']);cc=pathlib.Path(a[0]);assert hashlib.sha256(cc.read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
os.environ['LD_LIBRARY_PATH']=str(w/'host/usr/lib/aarch64-linux-gnu')
flags=[];i=1
while i<len(a):
 if a[i] in ['-c','-o','-MQ','-MF','-MT']:i+=2
 elif a[i] in ['-MD','-MMD']:i+=1
 else:flags.append(a[i]);i+=1
flags += ['-ffile-prefix-map='+str(p)+'=/aluminos-jemalloc-port','-ffile-prefix-map='+str(out)+'=/aluminos-jemalloc-build','-ffile-prefix-map='+str(w)+'=/aluminos-native-baseline','-fdebug-compilation-dir=/aluminos-native-baseline/build/aarch64-libc']
assert '-march=armv8-a' in flags and '-mno-outline-atomics' in flags
(out/'scaffold-hashes.json').write_text(json.dumps({f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(p.iterdir()) if f.is_file()},indent=2)+'\n')
(out/'baseline.json').write_text(json.dumps({'record':r,'libc_sha256':hashlib.sha256((w/'build/aarch64-libc/libc.a').read_bytes()).hexdigest(),'database_sha256':hashlib.sha256(db.read_bytes()).hexdigest(),'compiler_sha256':hashlib.sha256(cc.read_bytes()).hexdigest(),'LD_LIBRARY_PATH':os.environ['LD_LIBRARY_PATH']},indent=2)+'\n')
prepared=out/'prepared'
subprocess.run(['python3',str(p/'prepare.py'),str(p/'jemalloc-5.3.0.tar.bz2'),str(prepared)],check=True)
root=prepared/'jemalloc-5.3.0'
sources=re.search(r'C_SRCS := (.*?)\nifeq', (root/'Makefile').read_text(),re.S)[1]
sources=[root/x.replace('$(srcroot)','') for x in sources.replace('\\','').split()]
sources += [p/'native-services.c',p/'bootstrap-services.cpp']
commands=[];objects=[];failures=[]
for stage in ['symbols','final']:
 stageout=out/stage;stageout.mkdir()
 objects=[];failures=[]
 for src in sources:
  obj=stageout/(src.stem+'.o');is_c=src.suffix=='.c';f=flags[:]
  if is_c:f=[v for v in f if not(v.startswith('-std=') or v in ['-fno-rtti','-fno-exceptions','-nostdinc++','-Wno-vla-cxx-extension'])]+['-x','c','-std=c11']
  args=[str(cc),*f,'-I'+str(root/'include'),'-I'+str(p),*(['-DJEMALLOC_NO_PRIVATE_NAMESPACE'] if stage=='symbols' else []),'-MD','-MF',str(stageout/(src.stem+'.d')),'-c',str(src),'-o',str(obj)]
  commands.append({'argv':args,'cwd':r['directory']})
  with (stageout/(src.stem+'.log')).open('w') as log:code=subprocess.run(args,cwd=r['directory'],stdout=log,stderr=log).returncode
  if code:failures.append(src.name)
  else:objects.append(str(obj))
 if failures:break
 if stage=='symbols':
  nmtool=w/'host/usr/lib/llvm-19/bin/llvm-nm'
  symbols=subprocess.check_output([str(nmtool),'--defined-only','--extern-only',*objects],text=True)
  (out/'namespace-symbols.txt').write_text(symbols)
  names=set()
  for line in symbols.splitlines():
   parts=line.split()
   if len(parts)==3 and parts[1] in 'ABCDGRSTVW' and not parts[2].startswith('aluminos_je_'):names.add(parts[2])
  (root/'include/jemalloc/internal/private_namespace.h').write_text(''.join('#define '+n+' JEMALLOC_N('+n+')\n' for n in sorted(names)))
(out/'commands.json').write_text(json.dumps(commands,indent=2)+'\n')
(out/'failures.json').write_text(json.dumps(failures)+'\n')
nm=w/'host/usr/lib/llvm-19/bin/llvm-nm';ar=w/'host/usr/lib/llvm-19/bin/llvm-ar';ld=w/'host/usr/lib/llvm-19/bin/ld.lld'
if not failures:
 archive=out/'libaluminos-jemalloc-private.a'
 subprocess.run([str(ar),'rcsD',str(archive),*objects],check=True)
 subprocess.run([str(ld),'-r','-o',str(out/'jemalloc-private.rel.o'),*objects],check=True)
 for name,args in [('undefined-symbols.txt',['-u',str(out/'jemalloc-private.rel.o')]),('defined-symbols.txt',['--defined-only','--extern-only',str(out/'jemalloc-private.rel.o')])]:
  with (out/name).open('w') as f:subprocess.run([str(nm),*args],check=True,stdout=f)
 # Whole-archive final closure attempt without GC: no missing dependencies hidden.
 cmd=[str(ld),'--error-limit=0','--no-undefined','--entry=aluminos_je_malloc','-o',str(out/'closure.elf'),'--whole-archive',str(archive),'--no-whole-archive',str(w/'build/aarch64-libc/libc.a')]
 (out/'closure-command.json').write_text(json.dumps(cmd,indent=2)+'\n')
 with (out/'closure.log').open('w') as log:code=subprocess.run(cmd,stdout=log,stderr=log).returncode
 (out/'closure-unresolved.txt').write_text(''.join(n+'\n' for n in sorted(set(re.findall(r'undefined symbol: (.*)',(out/'closure.log').read_text())))))
 subprocess.run([str(ld),'-r','-o',str(out/'with-libc.rel.o'),str(out/'jemalloc-private.rel.o'),str(w/'build/aarch64-libc/libc.a')],check=True)
 with (out/'with-libc-undefined.txt').open('w') as f:subprocess.run([str(nm),'-u',str(out/'with-libc.rel.o')],stdout=f,check=True)
 (out/'closure-status.json').write_text(json.dumps({'exit_code':code,'runtime_executed':False})+'\n')
if not failures:
 subprocess.run(['python3',str(p/'verify-evidence.py'),str(out)],check=True)
(out/'hashes.json').write_text(json.dumps({str(f.relative_to(out)):hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(out.rglob('*')) if f.is_file()},indent=2)+'\n')
print(json.dumps({'output':str(out),'failures':failures}))
sys.exit(bool(failures))
