#!/usr/bin/env python3
"""Serial Spark2-only, targeted section rebuild; never modifies original inputs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import socket
import subprocess

if socket.gethostname().split('.')[0] != 'spark-a862':
    raise SystemExit('Run only on Spark2 (spark-a862); no local builds')
p = argparse.ArgumentParser()
p.add_argument('--output', required=True, type=Path, help='Fresh isolated output directory')
p.add_argument('--members', nargs='*', default=[], help='Additional libc members demonstrated coarse by preceding map')
p.add_argument('--ak-members', nargs='*', default=[], help='Demonstrated coarse AK members')
p.add_argument('--icu-members', nargs='*', default=[], help='Demonstrated coarse ICU common members')
a = p.parse_args()
w = Path.home() / 'Projects/AluminOS-cxx-entry'
old = w / 'build/x86_64-native-entry'
out = a.output.resolve()
if out.exists():
    raise SystemExit('Output must not exist; preserve every run')
out.mkdir(parents=True)
here = Path(__file__).resolve().parent
shutil.copy2(__file__, out / 'recipe.py')
llvm = w / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(w / 'host/usr/lib/aarch64-linux-gnu')
for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
    os.environ.pop(key, None)

def digest(path):
    with Path(path).open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()

def save(name, value):
    (out / name).write_text(json.dumps(value, indent=2) + '\n')

def run(name, args, cwd=None, check=True):
    args = list(map(str, args))
    cwd = cwd or w / 'build/x86_64-browser'
    save(name + '.command.json', {'cwd': str(cwd), 'argv': args})
    r = subprocess.run(args, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    (out / (name + '.log')).write_text(r.stdout)
    (out / (name + '.status')).write_text(str(r.returncode) + '\n')
    if check and r.returncode:
        raise SystemExit(f'{name} failed; see {out}')
    return r

strict_original = json.loads((old / 'strict.command.json').read_text())
archives = [Path(x) for x in strict_original if x.endswith('.a')]
original_hashes = {str(x): digest(x) for x in archives}
save('original-input-hashes.json', original_hashes)
shutil.copy2(old / 'strict.command.json', out / 'original-strict.command.json')
shutil.copy2(old / 'hashes.json', out / 'original-build-hashes.json')
save('tools.json', {str(llvm / x): digest(llvm / x) for x in ('clang++', 'ld.lld', 'llvm-ar', 'llvm-readelf', 'llvm-nm')})

def link(name, replacements=None):
    cmd = []
    for x in strict_original:
        if x == str(old / 'entry.elf'):
            x = str(out / (name + '.elf'))
        elif x.startswith('--Map='):
            x = '--Map=' + str(out / (name + '.map'))
        elif x.startswith('--why-extract='):
            x = '--why-extract=' + str(out / (name + '-extract.tsv'))
        elif replacements and x in replacements:
            x = str(replacements[x])
        cmd.append(x)
    r = run(name, cmd, check=False)
    undef = sorted(set(re.findall(r'undefined symbol: (.+)', r.stdout)))
    (out / (name + '-undefined.txt')).write_text(''.join(x + '\n' for x in undef))
    if r.returncode != 1 or not undef or any(x in r.stdout for x in ('duplicate symbol:', 'incompatible with', 'relocation out of range')):
        raise SystemExit('Unexpected strict result; inspect logs')
    return undef

before = link('before')
commands = json.loads((w / 'build/x86_64-libc/compile_commands.json').read_text())
members = ['sysdeps_aluminos_sysdeps.cpp.o', 'sysdeps_aluminos_glue.cpp.o'] + a.members
if len(members) != len(set(members)):
    raise SystemExit('Duplicate rebuild members')
libc = w / 'sysroots/x86_64/usr/lib/libc.a'
copy = out / 'libc.a'
shutil.copy2(libc, copy)
records = []
replacements = {str(libc): copy}
jobs = [(libc, copy, member, next(x for x in commands if Path(x['output']).name == member)) for member in members]
if a.ak_members:
    ak = w / 'build/x86_64-browser/lib/liblagom-ak.a'
    ak_copy = out / ak.name
    shutil.copy2(ak, ak_copy)
    replacements[str(ak)] = ak_copy
    ak_commands = json.loads((w / 'build/x86_64-browser/compile_commands.json').read_text())
    for member in a.ak_members:
        c = next(x for x in ak_commands if x['file'].endswith('/AK/' + member[:-2]))
        jobs.append((ak, ak_copy, member, c))
if a.icu_members:
    icu = w / 'sysroots/x86_64/usr/lib/libicuuc.a'
    icu_copy = out / icu.name
    shutil.copy2(icu, icu_copy)
    replacements[str(icu)] = icu_copy
    cwd = w / 'build/x86_64-icu/common'
    for member in a.icu_members:
        source = w / 'native-source/icu/source/common' / (member[:-3] + '.cpp')
        # -o prevents GNU make from remaking included dependency files even
        # under -n; only obtain the existing expanded compile recipe.
        r = run('icu-original-command-' + member, ['make', '-n', '-o', member[:-3] + '.d',
                    '-W', source, 'VERBOSE=1', member], cwd)
        lines = [x for x in r.stdout.splitlines() if x.startswith(str(llvm / 'clang++') + ' ')]
        if len(lines) != 1:
            raise SystemExit('Ambiguous ICU compile recipe')
        c = {'directory': str(cwd), 'command': lines[0], 'file': str(source), 'output': member}
        jobs.append((icu, icu_copy, member, c))
for archive, replacement, member, c in jobs:
    target = out / member
    original = subprocess.check_output([str(llvm / 'llvm-ar'), 'p', str(archive), member])
    (out / ('original-' + member)).write_bytes(original)
    run('original-sections-' + member, [llvm / 'llvm-readelf', '-SW', out / ('original-' + member)])
    run('original-symbols-' + member, [llvm / 'llvm-readelf', '-sW', out / ('original-' + member)])
    run('original-relocations-' + member, [llvm / 'llvm-objdump', '-r', '--demangle', out / ('original-' + member)])
    args = shlex.split(c['command'])
    # Redirect every compiler output, including depfiles, preserving all code flags.
    for flag, value in (('-o', str(target)), ('-MF', str(target) + '.d'), ('-MQ', str(target))):
        if flag in args:
            args[args.index(flag) + 1] = value
    if '-MT' in args:
        args[args.index('-MT') + 1] = str(target)
    args += ['-ffunction-sections', '-fdata-sections']
    run('compile-' + member, args, Path(c['directory']))
    run('sections-' + member, [llvm / 'llvm-readelf', '-SW', target])
    run('replace-' + member, [llvm / 'llvm-ar', 'rD', replacement, target])
    source = (Path(c['directory']) / c['file']).resolve()
    records.append({'archive': str(archive), 'member': member, 'original_command': c, 'source': str(source),
                    'source_sha256': digest(source), 'original_sha256': hashlib.sha256(original).hexdigest(),
                    'rebuilt_sha256': digest(target)})
for replacement in replacements.values():
    run('index-' + replacement.name, [llvm / 'llvm-ar', 'sD', replacement])
save('rebuilds.json', records)
after = link('after', replacements)
retained = {}
for archive, member, section in re.findall(r'(/[^\n ]+\.a)\(([^)]+)\):\(([^)]+)\)', (out / 'after.map').read_text()):
    if not section.startswith(('.debug', '.rela', '.comment', '.llvm', '.note')):
        retained.setdefault((archive, member), set()).add(section)
objects = []
for (archive, member), sections in sorted(retained.items()):
    data = subprocess.check_output([str(llvm / 'llvm-ar'), 'p', archive, member])
    objects.append({'archive': archive, 'member': member, 'sha256': hashlib.sha256(data).hexdigest(), 'retained_sections': sorted(sections)})
save('retained-objects.json', objects)
(out / 'lifecycle-sections.txt').write_text('\n'.join(x for x in (out / 'after.map').read_text().splitlines() if any(k in x for k in ('.init_array', '.preinit_array', '.fini_array', '.tdata', '.tbss'))) + '\n')
if original_hashes != {str(x): digest(x) for x in archives}:
    raise SystemExit('Original input changed during build')
save('summary.json', {'host': socket.gethostname(), 'target': 'x86_64-unknown-aluminos', 'parallel_jobs': 1,
    'before_count': len(before), 'after_count': len(after), 'removed': sorted(set(before)-set(after)),
    'added': sorted(set(after)-set(before)), 'strict_exit': 1, 'execution_claim': False,
    'original_inputs_unchanged': True, 'replacement_hashes': {str(x): digest(x) for x in replacements.values()}, 'retained_member_count': len(objects)})
print(f'{len(before)} -> {len(after)} unresolved; strict failure preserved; {out}')
