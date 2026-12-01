# SPDX-License-Identifier: MIT
"""Build the ext4 C workload against authenticated current mlibc runtime inputs.
Invoked only by the normal remote xtask build. No browser entry is linked.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/'toolchains/cxx/current'))
from freeze import sha, freeze


def package(manifest, digest, output, git=False):
    if sha(manifest) != digest:
        raise ValueError('runtime donor manifest digest mismatch')
    donor = json.loads(manifest.read_text())
    if donor.get('schema') != 1 or donor.get('kind') != 'aluminos-current-js-x86_64':
        raise ValueError('expected current runtime donor')
    names = ('libc++.a', 'libc++abi.a', 'libc.a', 'allocator-bridge.o')
    if git: names = ('libz.a', *names)
    else: names = ('libsqlite3.a', *names)
    selected = []
    for name in names:
        records = [r for r in donor['inputs'] if r['name'] == name]
        if len(records) != 1 or not Path(records[0]['source']).is_absolute() or sha(Path(records[0]['source'])) != records[0]['sha256']:
            raise ValueError('runtime donor input mismatch: '+name)
        selected.append(records[0])
    output.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix='ext4-program-package-', dir=output.parent))
    sdk = ROOT/'target/ladybird-upgrade/current-sdk'
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    sysroot = sdk/'sysroots/x86_64'
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    for name in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(name, None)
    def run(label, argv):
        argv = list(map(str, argv))
        (work/(label+'.command.json')).write_text(json.dumps(argv, indent=2)+'\n')
        result = subprocess.run(argv, env=env, capture_output=True)
        (work/(label+'.log')).write_bytes(result.stdout+result.stderr)
        if result.returncode:
            raise RuntimeError(label+': '+result.stderr.decode(errors='replace')[-4000:])
        return result.stdout.decode().strip()
    resource = run('resource', [llvm/'clang', '-print-resource-dir'])
    run('runtime-abi', [llvm/'clang', '--target=x86_64-unknown-aluminos', '--sysroot='+str(sysroot),
        '-std=c11', '-Wall', '-Wextra', '-Werror', '-D_GNU_SOURCE=1', '-nostdinc',
        '-isystem', sysroot/'usr/include', '-isystem', Path(resource)/'include',
        '-I', ROOT/'personality/libc/include', '-fsyntax-only', ROOT/'personality/libc/runtime/abi/target.c'])
    source = ROOT/('toolchains/git/entry.c' if git else 'toolchains/ext4/filesystem_program.c')
    obj = work/'filesystem_program.o'
    run('compile', [llvm/'clang', '--target=x86_64-unknown-aluminos', '--sysroot='+str(sysroot),
        '-std=c11', '-Wall', '-Wextra', '-Werror', '-O2', '-ffreestanding', '-fno-stack-protector',
        '-fno-pic', '-fno-pie', '-funwind-tables', '-ftls-model=local-exec', '-D__aluminos__=1',
        '-D_GNU_SOURCE=1', '-nostdinc', '-isystem', sysroot/'usr/include', '-isystem', Path(resource)/'include',
        '-mno-red-zone', '-mcmodel=kernel', '-march=x86-64', '-MD', '-MF', work/'headers.d',
        '-Daluminos_git_ext4_entry_v1=aluminos_native_entry_v1' if git else '-Daluminos_sqlite_ext4_entry_v1=aluminos_native_entry_v1',
        '-c', source, '-o', obj])
    archive = work/'libAluminOSFilesystemProgram.a'
    run('archive', [llvm/'llvm-ar', 'rcsD', archive, obj])
    inputs = [dict(name=archive.name, source=str(archive), sha256=sha(archive))]
    if git:
        # Build from the pinned archive through the same runner, then copy its
        # product into this immutable closure before linking the kernel.
        run('git-build', [sys.executable, ROOT/'toolchains/git/build.py'])
        git_archive = ROOT/'target/git-port/git-2.56.0/libAluminOSGit.a'
        destination = work/git_archive.name
        shutil.copyfile(git_archive, destination)
        inputs.append(dict(name=destination.name, source=str(destination), sha256=sha(destination)))
    for record in selected:
        destination = work/record['name']
        shutil.copyfile(record['source'], destination)
        if sha(destination) != record['sha256']:
            raise ValueError('runtime changed during copy')
        inputs.append(dict(record, source=str(destination)))
    receipt = dict(schema=1, kind='aluminos-native-x86_64', entry='ext4-git' if git else 'ext4', inputs=inputs,
        donor=dict(manifest=str(manifest), sha256=digest), source_sha256=sha(source),
        tools={str(llvm/name):sha(llvm/name) for name in ('clang', 'llvm-ar')})
    packaged = work/'manifest.json'
    packaged.write_text(json.dumps(receipt, indent=2)+'\n')
    freeze(packaged, sha(packaged), output)


if __name__ == '__main__':
    package(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]), git=sys.argv[4:]==["--git"])
