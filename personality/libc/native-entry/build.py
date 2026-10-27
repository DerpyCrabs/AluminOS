#!/usr/bin/env python3
"""Spark2-only, serial x86 closure build using existing pinned real archives."""
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import socket
import subprocess

if socket.gethostname().split('.')[0] != 'spark-a862':
    raise SystemExit('Build only on isolated Spark2 (spark-a862)')
work = Path.home() / 'Projects/AluminOS-cxx-entry'
here = Path(__file__).resolve().parent
out = work / 'build/x86_64-native-entry'
out.mkdir(parents=True, exist_ok=True)
llvm = work / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(work / 'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
    os.environ.pop(key, None)

def run(name, command, check=True):
    command = list(map(str, command))
    (out / (name + '.command.json')).write_text(json.dumps(command, indent=2) + '\n')
    result = subprocess.run(command, cwd=work / 'build/x86_64-browser', text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (out / (name + '.log')).write_text(result.stdout)
    (out / (name + '.status')).write_text(str(result.returncode) + '\n')
    if check and result.returncode:
        raise SystemExit(f'{name} failed: {result.stdout}')
    return result

# Match the closest working real AK compilation, including protected frames.
commands = json.loads((work / 'build/x86_64-browser/compile_commands.json').read_text())
base = next(c for c in commands if c['file'].endswith('/AK/String.cpp'))
args = shlex.split(base['command'])
compile_args = []
i = 0
while i < len(args):
    if args[i] in ('-o', '-c'):
        i += 2
    else:
        compile_args.append(args[i]); i += 1
run('compile', [*compile_args, '-ffunction-sections', '-fdata-sections',
                '-fno-color-diagnostics', '-c', here / 'entry.cpp', '-o', out / 'entry.o'])
run('entry-header', [llvm / 'llvm-readelf', '-h', out / 'entry.o'])
run('archive', [llvm / 'llvm-ar', 'rcsD', out / 'libaluminos-native-entry.a', out / 'entry.o'])
lib = work / 'build/x86_64-browser/lib'
syslib = work / 'sysroots/x86_64/usr/lib'
archives = [out / 'libaluminos-native-entry.a']
archives += [lib / f'liblagom-{n}.a' for n in ('url', 'textcodec', 'unicode', 'ak')]
archives += [syslib / f'lib{n}.a' for n in ('icuuc', 'icudata', 'simdutf', 'c++', 'c++abi', 'c')]
archives += [syslib / 'aluminos/libclang_rt.builtins-x86_64.a']
roots = ['aluminos_native_entry_v1', 'aluminos_libc_tcb_layout_v1',
         'aluminos_libc_construct_tcb_v1', 'aluminos_libc_publish_initial_tls_v1',
         '_ZN5mlibc9init_libcEv']
root_args = [arg for root in roots for arg in ('--undefined', root)]
# A relocatable closure is a consumable intermediate, never an executable proof.
# It preserves undefined services honestly, with section GC and no whole archive.
run('closure', [llvm / 'ld.lld', '-r', '--gc-sections', *root_args,
                '--Map=' + str(out / 'closure.map'),
                '--why-extract=' + str(out / 'why-extract.tsv'),
                '--start-group', *archives, '--end-group', '-o', out / 'entry-closure.o'])
run('symbols', [llvm / 'llvm-nm', '--undefined-only', out / 'entry-closure.o'])
run('sections', [llvm / 'llvm-readelf', '-SW', out / 'entry-closure.o'])
run('relocations', [llvm / 'llvm-readelf', '-r', out / 'entry-closure.o'])
run('entry-disassembly', [llvm / 'llvm-objdump', '-dr', '--demangle', out / 'entry.o'])
result = run('strict', [llvm / 'ld.lld', '-static', '--no-undefined', '--error-limit=0',
                       '--gc-sections', *root_args, '-T', here / 'image.ld',
                       '--Map=' + str(out / 'strict.map'),
                       '--why-extract=' + str(out / 'strict-extract.tsv'),
                       '--start-group', *archives, '--end-group',
                       '-o', out / 'entry.elf'], check=False)
undefined = sorted(set(re.findall(r'undefined symbol: (.+)', result.stdout)))
(out / 'undefined.txt').write_text(''.join(s + '\n' for s in undefined))
if result.returncode == 0 or not undefined or any(s in result.stdout for s in ('duplicate symbol:', 'incompatible with', 'relocation out of range')):
    raise SystemExit('Expected missing-backend strict failure not observed; inspect strict.log')
# Map distinguishes extracted members from sections actually retained by GC.
retained = {}
for archive, member, section in re.findall(r'(/[^\n ]+\.a)\(([^)]+)\):\(([^)]+)\)', (out / 'strict.map').read_text()):
    if section.startswith(('.debug', '.rela', '.comment', '.llvm', '.note')):
        continue
    retained.setdefault((archive, member), set()).add(section)
objects = []
for archive, member in sorted(retained):
    data = subprocess.check_output([str(llvm / 'llvm-ar'), 'p', archive, member])
    objects.append({'archive': archive, 'member': member, 'bytes': len(data),
                    'sha256': hashlib.sha256(data).hexdigest(),
                    'retained_sections': sorted(retained[archive, member])})
(out / 'retained-objects.json').write_text(json.dumps(objects, indent=2) + '\n')
(out / 'lifecycle-sections.txt').write_text('\n'.join(
    line for line in (out / 'strict.map').read_text().splitlines()
    if any(x in line for x in ('.init_array', '.preinit_array', '.fini_array', '.tdata', '.tbss'))) + '\n')
blocks = (out / 'relocations.log').read_text().split('\n\n')
(out / 'lifecycle-relocations.txt').write_text('\n\n'.join(
    b for b in blocks if any(x in b.split('\n')[0] for x in (
        '.rela.init_array', '.rela.fini_array', '.rela.preinit_array'))) + '\n')
inputs = archives + [here / n for n in ('entry.cpp', 'entry.h', 'image.ld', 'build.py')]
inputs += [llvm / n for n in ('clang++', 'ld.lld', 'llvm-ar')]
inputs += [out / 'entry.o', out / 'entry-closure.o']
source_paths = [work / 'native-source' / p for p in (
    'ladybird/AK/String.cpp', 'ladybird/Libraries/LibURL/Parser.cpp',
    'ladybird/Libraries/LibGC/NanBoxedValue.h', 'ladybird/Libraries/LibGC/Heap.cpp',
    'ladybird/Libraries/LibJS/Script.h', 'ladybird/Libraries/LibJS/Runtime/VM.h',
    'mlibc/sysdeps/aluminos/glue.cpp', 'mlibc/sysdeps/aluminos/sysdeps.cpp',
    'mlibc/options/elf/generic/startup.cpp')]
inputs += source_paths
(out / 'summary.json').write_text(json.dumps({
    'host': socket.gethostname(), 'target': 'x86_64-unknown-aluminos',
    'parallel_jobs': 1, 'roots': roots, 'strict_exit': result.returncode,
    'undefined_count': len(undefined), 'retained_member_count': len(objects),
    'retained_archives': sorted(set(o['archive'] for o in objects)),
    'execution_claim': False,
}, indent=2) + '\n')
(out / 'hashes.json').write_text(json.dumps([
    {'path': str(p), 'bytes': p.stat().st_size,
     'sha256': hashlib.file_digest(p.open('rb'), 'sha256').hexdigest()}
    for p in inputs], indent=2) + '\n')
print(f'x86_64 entry archive and relocatable closure built; strict link failed honestly: {len(undefined)} undefined symbols. Output: {out}')
