#!/usr/bin/env python3
"""Compile ABI assertions against the existing pinned x86 generated sysroot."""
import hashlib, json, pathlib, socket, subprocess
assert socket.gethostname()=='spark-a862','Spark2 only'
root=pathlib.Path(__file__).resolve().parents[1]
out=root/'evidence';out.mkdir(exist_ok=True)
subprocess.run(['python3',str(root/'abi/generate-export-check.py')],check=True)
base=pathlib.Path('/home/crab/Projects/AluminOS-cxx-entry')
resource=subprocess.check_output(['/usr/bin/clang','-print-resource-dir'],text=True).strip()
command=['/usr/bin/clang','--target=x86_64-unknown-none','-std=c11','-D_GNU_SOURCE=1','-ffreestanding','-nostdinc',
    '-isystem',str(pathlib.Path(resource)/'include'),'-isystem',str(base/'sysroots/x86_64/usr/include'),'-I',str(base/'recipe/personality/libc/include'),
    '-MD','-MF',str(out/'target-abi.d'),'-c',str(root/'abi/target.c'),'-o',str(out/'target-abi.o')]
p=subprocess.run(command,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
(out/'target-abi.log').write_text(p.stdout)
(out/'target-abi-command.json').write_text(json.dumps({'argv':command,'returncode':p.returncode},indent=2)+'\n')
assert p.returncode==0,p.stdout
paths=(out/'target-abi.d').read_text().replace('\\\n','').split(':',1)[1].split()
(out/'target-headers.sha256').write_text(''.join(hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()+'  '+p+'\n' for p in sorted(set(paths))))
(out/'target-abi-object.sha256').write_text(hashlib.sha256((out/'target-abi.o').read_bytes()).hexdigest()+'  target-abi.o\n')
(out/'clang-version.log').write_text(subprocess.check_output(['/usr/bin/clang','--version'],text=True))
print('PASS: pinned mlibc target layouts/constants; x86 compile only')
