#!/usr/bin/env python3
"""Compile the real allocator bridge with the pin's original libc C++ recipe."""
import hashlib,json,os,pathlib,shlex,socket,subprocess
assert socket.gethostname()=='spark-a862'
root=pathlib.Path(__file__).resolve().parents[1];out=root/'evidence';out.mkdir(exist_ok=True)
base=pathlib.Path('/home/crab/Projects/AluminOS-cxx-entry')
recipe=json.loads((base/'build/x86_64-native-entry-sections-04/rebuilds.json').read_text())[0]['original_command']
original=shlex.split(recipe['command']);argv=[];i=0
while i<len(original):
    token=original[i]
    if token in ['-o','-c','-MF','-MQ']:
        i+=2;continue
    argv.append(token);i+=1
argv+=['-ffunction-sections','-fdata-sections','-MF',str(out/'bridge.d'),'-c',str(root/'bridge/allocator.cpp'),'-o',str(out/'allocator-bridge.o')]
env=os.environ.copy();env['LD_LIBRARY_PATH']=str(base/'host/usr/lib/aarch64-linux-gnu')+':'+env.get('LD_LIBRARY_PATH','')
p=subprocess.run(argv,cwd=recipe['directory'],env=env,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
(out/'bridge.log').write_text(p.stdout)
(out/'bridge-command.json').write_text(json.dumps({'argv':argv,'cwd':recipe['directory'],'LD_LIBRARY_PATH':env['LD_LIBRARY_PATH'],'returncode':p.returncode},indent=2)+'\n')
assert p.returncode==0,p.stdout
paths=(out/'bridge.d').read_text().replace('\\\n','').split(':',1)[1].split()
files=[pathlib.Path(recipe['directory'])/p for p in paths]
(out/'bridge-inputs.sha256').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest()+'  '+str(p.resolve())+'\n' for p in sorted(set(files))))
(out/'bridge-object.sha256').write_text(hashlib.sha256((out/'allocator-bridge.o').read_bytes()).hexdigest()+'  allocator-bridge.o\n')
p=subprocess.run([str(base/'host/usr/lib/llvm-19/bin/llvm-nm'),str(out/'allocator-bridge.o')],env=env,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
(out/'bridge-symbols.log').write_text(p.stdout);assert p.returncode==0
assert 'aluminos_personality_path_allocate' in p.stdout and 'aluminos_personality_path_free' in p.stdout
print('PASS: actual pinned mlibc allocator bridge x86 compile, dependencies and object hashed')
