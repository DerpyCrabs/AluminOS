#!/usr/bin/env python3
import pathlib,sys,json,hashlib,shlex,subprocess
root=pathlib.Path(sys.argv[1]).resolve();out=pathlib.Path(sys.argv[2]).resolve();out.mkdir(exist_ok=False)
here=pathlib.Path(__file__).resolve().parent
entry=next(e for e in json.loads((root/'work/build/aarch64-libc/compile_commands.json').read_text()) if e['file'].endswith('/allocator.cpp'))
a=shlex.split(entry['command']);assert hashlib.sha256(pathlib.Path(a[0]).read_bytes()).hexdigest()=='4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
flags=[];i=1
while i<len(a):
 if a[i] in ('-MD','-c'):i+=1;continue
 if a[i] in ('-MQ','-MF','-o'):i+=2;continue
 if a[i]==entry['file']:i+=1;continue
 flags.append(a[i]);i+=1
command=[a[0],'-I'+str(here),*flags,'-c',str(here/'native-latency.cpp'),'-o',str(out/'memory-latency.o')]
(out/'command.json').write_text(json.dumps(dict(argv=command,cwd=entry['directory']),indent=2)+'\n')
with (out/'build.log').open('w') as f:p=subprocess.run(command,cwd=entry['directory'],stdout=f,stderr=subprocess.STDOUT)
if p.returncode:sys.exit(p.returncode)
(out/'hashes.json').write_text(json.dumps({p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in (here/'native-latency.cpp',here/'retention-log.h',out/'memory-latency.o')},indent=2)+'\n')
