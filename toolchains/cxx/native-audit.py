#!/usr/bin/env python3
"""Inspect real archives, enumerate unresolved symbols, and require link failure."""
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys

if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5'):
    raise SystemExit('Use Spark 2/3 only')
arch = sys.argv[1]
if arch not in ('aarch64', 'x86_64'):
    raise SystemExit('Unsupported architecture')
here = Path(__file__).resolve().parent
work = Path(os.environ.get('CXX_WORK', str(Path.home() / 'Projects/AluminOS-cxx-entry')))
llvm = work / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(work / 'host/usr/lib/aarch64-linux-gnu')
sysroot = work / 'sysroots' / arch
runtime = '--runtime' in sys.argv[2:]
out = work / ('logs/runtime' if runtime else 'logs/native') / arch
out.mkdir(parents=True, exist_ok=True)
archives = [work / f'build/{arch}-native-lagom/lib/liblagom-ak.a',
            work / f'build/{arch}-native-lagom/lib/liblagom-coreminimal.a',
            sysroot / 'usr/lib/libsimdutf.a', sysroot / 'usr/lib/libc++.a',
            sysroot / 'usr/lib/libc++abi.a']
if runtime:
    archives += [sysroot / 'usr/lib/libc.a', sysroot / f'usr/lib/aluminos/libclang_rt.builtins-{arch}.a']
summary = []
defined, required, weak = set(), set(), set()
for archive in archives:
    headers = subprocess.check_output([str(llvm / 'llvm-readobj'), '--file-headers', str(archive)], text=True)
    machines = re.findall(r'Machine: (\S+)', headers)
    expected = 'EM_AARCH64' if arch == 'aarch64' else 'EM_X86_64'
    if not machines or set(machines) != {expected} or headers.count('Type: Relocatable') != len(machines):
        raise SystemExit(f'Unexpected archive member: {archive}')
    summary.append({'archive': str(archive), 'sha256': hashlib.file_digest(archive.open('rb'), 'sha256').hexdigest(),
                    'bytes': archive.stat().st_size, 'members': len(machines), 'machine': expected})
    raw = subprocess.check_output([str(llvm / 'llvm-nm'), '--extern-only', '--format=posix', str(archive)], text=True)
    (out / (archive.name + '.nm.txt')).write_text(raw)
    for line in raw.splitlines():
        fields = line.split()
        if len(fields) < 2 or len(fields[1]) != 1:
            continue
        symbol, kind = fields[:2]
        if kind == 'U':
            required.add(symbol)
        elif kind in ('w', 'v'):
            weak.add(symbol)
        else:
            defined.add(symbol)
(out / 'archives.json').write_text(json.dumps(summary, indent=2) + '\n')
(out / 'undefined-required.txt').write_text(''.join(s + '\n' for s in sorted(required - defined)))
(out / 'undefined-weak.txt').write_text(''.join(s + '\n' for s in sorted(weak - defined)))
# Link every object: no GC hiding a required symbol, no unresolved-symbol escape.
command = [str(llvm / 'ld.lld'), '-static', '--no-undefined', '--error-limit=0',
           '--whole-archive', *map(str, archives), '--no-whole-archive',
           '-e', 'aluminos_link_entry', '-o', str(out / 'missing-runtime.elf')]
if runtime:
    command = [str(llvm / 'ld.lld'), '-static', '--no-undefined', '--error-limit=0',
               '--whole-archive', *map(str, archives[:2]), '--no-whole-archive',
               '--start-group', *map(str, archives[2:]), '--end-group',
               '-e', 'aluminos_link_entry', '-o', str(out / 'missing-runtime.elf')]
result = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
link_status = result.returncode
(out / 'link-command.json').write_text(json.dumps(command, indent=2) + '\n')
(out / 'link.log').write_text(result.stdout)
link_undefined = sorted(set(re.findall(r'undefined symbol: (.+)', result.stdout)))
(out / 'undefined-link.txt').write_text(''.join(s + '\n' for s in link_undefined))
(out / 'link.status').write_text(str(result.returncode) + '\n')
if result.returncode == 0 or 'undefined symbol:' not in result.stdout:
    raise SystemExit('Expected unresolved-runtime link failure was not observed')
# Do not confuse multiple definitions/target mismatch with the intended failure.
if 'duplicate symbol:' in result.stdout or 'incompatible with' in result.stdout:
    raise SystemExit('Link failed for an unexpected archive defect')
if list(sysroot.rglob('*.so')) or list(sysroot.rglob('*.so.*')):
    raise SystemExit('Shared object present in target sysroot')
# Reuse the actual compile command to test installed ABI headers and TLS emission.
commands = json.loads((work / f'build/{arch}-native-lagom/compile_commands.json').read_text())
import shlex
command = shlex.split(commands[0]['command'])
# Keep target/includes/flags, replace C++ compilation with the C ABI probe.
command[0] = str(llvm / 'clang')
args = []
i = 1
while i < len(command):
    arg = command[i]
    if arg in ('-o', '-c'):
        i += 2
        continue
    if arg.startswith('-std=') or arg in ('-fno-exceptions', '-nostdinc++'):
        i += 1
        continue
    args.append(arg)
    i += 1
probe = here / 'probe/abi-contract.c'
cmd = [command[0], *args, '-std=c11', '-c', str(probe), '-o', str(out / 'abi-contract.o')]
result = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
(out / 'abi-contract.log').write_text(result.stdout)
(out / 'abi-command.json').write_text(json.dumps(cmd, indent=2) + '\n')
if result.returncode:
    raise SystemExit('ABI compile failed; see abi-contract.log')
disassembly = subprocess.check_output([str(llvm / 'llvm-objdump'), '-dr', str(out / 'abi-contract.o')], text=True)
(out / 'abi-disassembly.txt').write_text(disassembly)
if arch == 'aarch64' and ('TPIDR_EL1' not in disassembly or 'TPIDR_EL0' in disassembly):
    raise SystemExit('Unexpected ARM TLS register')
print(f'{arch}: {len(archives)} native archives, {sum(x["members"] for x in summary)} ELF members; '
      f'{len(required - defined)} required + {len(weak - defined)} weak unresolved symbols. '
      f'Final link FAILED as required (status {link_status}); ABI header/TLS compile passed.')

if runtime:
    native = [s for s in link_undefined if s.startswith('aluminos_libc_')]
    other = [s for s in link_undefined if not s.startswith('aluminos_libc_')]
    (out / 'native-imports.txt').write_text(''.join(s + '\n' for s in native))
    (out / 'remaining-runtime.txt').write_text(''.join(s + '\n' for s in other))
    print(f'LLD confirms {len(native)} native imports and {len(other)} other unresolved symbols.')
    if other or not native:
        raise SystemExit('Runtime closure regressed: expected native imports only')
