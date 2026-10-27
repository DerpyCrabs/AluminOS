#!/usr/bin/env python3
"""Compile one genuine allocator bridge on Spark1, without mutating libc inputs."""
import hashlib,json,os,pathlib,socket,subprocess
root=pathlib.Path(__file__).resolve().parent
assert socket.gethostname().split('.')[0]=='spark-13c3'
base=pathlib.Path('/home/crab/Projects/AluminOS-cxx-arm/browser-base')
argv=json.loads((root/'arm-libc-command.json').read_text()); argv=argv[:argv.index('-c')]
assert hashlib.sha256(pathlib.Path(argv[0]).read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
assert not (root/'allocator-bridge.o').exists()
argv+=['-MD','-MF',str(root/'bridge.d'),'-c',str(root/'allocator.cpp'),'-o',str(root/'allocator-bridge.o')]
env=dict(os.environ,LD_LIBRARY_PATH=str(base/'host/usr/lib/aarch64-linux-gnu'))
cwd=base/'build/aarch64-libc'
(root/'bridge-command.json').write_text(json.dumps(dict(argv=argv,cwd=str(cwd),LD_LIBRARY_PATH=env['LD_LIBRARY_PATH']),indent=2)+'\n')
with (root/'bridge-build.log').open('w') as f:
 result=subprocess.run(argv,cwd=cwd,env=env,stdout=f,stderr=subprocess.STDOUT)
(root/'bridge-build.status').write_text(str(result.returncode)+'\n'); result.check_returncode()
for tool,args,name in [('llvm-readelf',['-h','-r'],'bridge-readelf.txt'),('llvm-nm',['-C'],'bridge-symbols.txt')]:
 with (root/name).open('w') as f: subprocess.run([str(base/'host/usr/lib/llvm-19/bin'/tool),*args,str(root/'allocator-bridge.o')],env=env,stdout=f,check=True)
with (root/'clang-version.txt').open('w') as f: subprocess.run([argv[0],'--version'],env=env,stdout=f,check=True)
# Dependency file is clang's complete compiler-selected internal header set.
import shlex
text=(root/'bridge.d').read_text().replace('\\\n',' ')
paths=shlex.split(text.split(':',1)[1]); records={}
for name in paths:
 p=pathlib.Path(name); p=p if p.is_absolute() else cwd/p; p=p.resolve()
 records[str(p)]=hashlib.sha256(p.read_bytes()).hexdigest()
(root/'bridge-inputs.json').write_text(json.dumps(records,indent=2)+'\n')
print(hashlib.sha256((root/'allocator-bridge.o').read_bytes()).hexdigest())
