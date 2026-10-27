#!/usr/bin/env python3
"""Cross-compile ABI tests; negative macro test; inspect upstream TCB layout.
No generated target code is executed and no native services are mocked.
"""
import json, os, re, shlex, socket, struct, subprocess, sys
from pathlib import Path
if socket.gethostname().split('.')[0] not in ('spark-a862','spark-acb5'):
    raise SystemExit('Use Spark 2/3 only')
arch=sys.argv[1]
if arch not in ('aarch64','x86_64'): raise SystemExit('Bad arch')
work=Path(os.environ.get('CXX_WORK',str(Path.home()/'Projects/AluminOS-cxx-entry')))
here=Path(__file__).resolve().parent
out=work/'logs/runtime'/arch
llvm=work/'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH']=str(work/'host/usr/lib/aarch64-linux-gnu')
commands=json.loads((work/f'build/{arch}-libc/compile_commands.json').read_text())
entry=next(c for c in commands if c['file'].endswith('sysdeps/aluminos/glue.cpp'))
args=entry.get('arguments') or shlex.split(entry['command'])
base=[]; i=0
while i<len(args):
    if args[i] in ('-o','-c','-MQ','-MF','-MT'):
        i+=2; continue
    if args[i] in ('-MD',):
        i+=1; continue
    base.append(args[i]);i+=1
for name in ('runtime-contract.cpp','runtime-c-abi.c'):
    cmd=base.copy()
    if name.endswith('.c'):
        cmd[0]=str(llvm/'clang')
        cmd=[a for a in cmd if not a.startswith('-std=') and a not in ('-nostdinc++','-fno-rtti','-fno-exceptions')]
        cmd+=['-std=c11']
    cmd+=['-c',str(here/'tests'/name),'-o',str(out/(name+'.o'))]
    p=subprocess.run(cmd,cwd=entry['directory'],capture_output=True,text=True)
    (out/(name+'.log')).write_text(p.stdout+p.stderr)
    if p.returncode: raise SystemExit('Contract compile failed: '+name)
    # Enforce target identity: the same test must reject __linux__.
    neg=subprocess.run(cmd+['-D__linux__=1'],cwd=entry['directory'],capture_output=True,text=True)
    (out/(name+'.negative.log')).write_text(neg.stdout+neg.stderr)
    if neg.returncode==0 or 'Wrong target OS' not in neg.stderr:
        raise SystemExit('Negative target test failed: '+name)
glue=work/f'build/{arch}-libc/libc.a.p/sysdeps_aluminos_glue.cpp.o'
nm=subprocess.check_output([str(llvm/'llvm-nm'),'--format=posix',str(glue)],text=True)
line=next(l for l in nm.splitlines() if l.startswith('aluminos_libc_tcb_layout_v1 '))
_,_,offset,size=line.split()
if int(size,16)!=18*8: raise SystemExit('TCB descriptor size mismatch')
blob=out/'tcb-rodata.bin'
subprocess.run([str(llvm/'llvm-objcopy'),'--dump-section',f'.rodata={blob}',str(glue)],check=True)
data=blob.read_bytes()[int(offset,16):int(offset,16)+int(size,16)]
keys='abi_version size alignment upstream_tp_tcb_offset self_pointer dtv_size dtv_pointers tid did_exit stack_canary cancel_bits local_keys stack_size stack_address guard_size cxa_thread_exit_handlers local_key_size local_key_count'.split()
layout=dict(zip(keys,struct.unpack('<18Q',data)))
(out/'tcb-layout.json').write_text(json.dumps(layout,indent=2)+'\n')
# Audit actual instruction streams, not source strings inside disabled branches.
for archive in (work/f'sysroots/{arch}/usr/lib/libc.a',work/f'sysroots/{arch}/usr/lib/aluminos/libclang_rt.builtins-{arch}.a'):
    code=subprocess.check_output([str(llvm/'llvm-objdump'),'-d',str(archive)],text=True)
    if re.search(r'\t(?:syscall|sysenter|svc)\b',code):
        raise SystemExit('Unexpected trap/syscall instruction in '+str(archive))
    if 'libc.a' == archive.name and arch=='aarch64' and 'TPIDR_EL0' in code:
        raise SystemExit('EL0 TLS access in native libc')
    if archive.name=='libc.a' and 'options_rtld_generic_main.cpp.o' in code:
        raise SystemExit('ELF loader included')
(out/'contracts.txt').write_text('C and C++ ABI checks passed; both negative Linux-macro compiles rejected.\nTCB layout read from target ELF. No syscall/svc instruction or ELF loader member found.\n')
print(arch,layout)

# Fully link a standalone TLS arithmetic fixture, never a runtime/kernel image.
# No invented libc/native definitions are used. 64-byte TLS alignment catches
# incorrect "ARM TLS always starts at TP+16" assumptions.
abi = json.loads((out / 'abi-command.json').read_text())
cmd=[]; i=0
while i < len(abi):
    if abi[i] in ('-c', '-o'):
        i += 2; continue
    cmd.append(abi[i]); i+=1
fixture = out / 'tls-layout.o'
subprocess.run(cmd + ['-c', str(here/'tests/tls-layout.c'), '-o', str(fixture)], check=True)
elf=out/'tls-layout-fixture.elf'
subprocess.run([str(llvm/'ld.lld'),'-static','--no-undefined','-e','aluminos_tls_layout_anchor',str(fixture),'-o',str(elf)],check=True)
layout_asm=subprocess.check_output([str(llvm/'llvm-objdump'),'-d',str(elf)],text=True)
(out/'tls-layout-disassembly.txt').write_text(layout_asm)
(out/'tls-layout-program-headers.txt').write_text(subprocess.check_output([str(llvm/'llvm-readobj'),'--program-headers',str(elf)],text=True))
if arch=='aarch64' and ('TPIDR_EL1' not in layout_asm or '#0x40' not in layout_asm):
    raise SystemExit('Unexpected AArch64 aligned TLS offset')
if arch=='x86_64' and '-0x40' not in layout_asm:
    raise SystemExit('Unexpected x86 aligned TLS offset')
print(arch, '64-byte-aligned TLS ELF fixture linked; NOT executed')
