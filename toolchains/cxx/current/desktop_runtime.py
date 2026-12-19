#!/usr/bin/env python3
"""Build the desktop runtime against the selected SDK."""
import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from frg_reactivation import derive, flags, recipe
sys.path.insert(0, str(HERE))
from input_cache import digest as sha
from mlibc_bulk_read import derive as derive_bulk_read
from mlibc_join import prepare as prepare_join

import native_allocator
from target import architecture


def allocator_inputs(entry, output, run):
    """Reuse SDK-owned derivations, then snapshot mutable cache files for packaging."""
    work = entry/'build/current-allocator'
    work.mkdir(parents=True, exist_ok=True)
    bridge = work/'base-allocator-bridge.o'
    depfile = work/'base-allocator-bridge.d'
    receipt = work/'base-allocator-bridge.json'
    compiler = entry/'host/usr/lib/llvm-19/bin/clang++'
    source = ROOT/'personality/libc/runtime/bridge/allocator.cpp'
    options = flags(recipe(entry, 'options_internal_generic_allocator.cpp.o'))
    identity = dict(compiler=sha(compiler), source=sha(source), options=options)
    old = json.loads(receipt.read_text()) if receipt.is_file() else {}
    if not (old.get('identity') == identity and bridge.is_file()
            and old.get('output') == sha(bridge)
            and all(Path(p).is_file() and sha(Path(p)) == h
                    for p, h in old.get('dependencies', {}).items())):
        run('base-bridge', [compiler, *options, '-MD', '-MF', depfile, '-c',
            source, '-o', bridge], entry/f'build/{architecture()}-libc')
        import shlex
        dependencies = shlex.split(depfile.read_text().replace('\\\n', ' ').split(':', 1)[1])
        receipt.write_text(json.dumps(dict(identity=identity, output=sha(bridge),
            dependencies={str((entry/f'build/{architecture()}-libc'/p).resolve()):
                sha((entry/f'build/{architecture()}-libc'/p).resolve()) for p in dependencies}), indent=2)+'\n')
    base, corrected, proof = derive(entry, entry/f'build/{architecture()}-libc/libc.a', bridge, work/'frg')
    # Copies, never hardlinks: the next invalidation overwrites cache outputs.
    snapshot = output/'frg'
    snapshot.mkdir(exist_ok=True)
    for name in ('libc.a', 'allocator-bridge.o', 'manifest.json'):
        shutil.copyfile(proof.parent/name, snapshot/name)
    shutil.copytree(proof.parent/'include', snapshot/'include', dirs_exist_ok=True)
    shutil.copyfile(receipt, snapshot/'base-allocator-bridge.json')
    return snapshot/'libc.a', snapshot/'allocator-bridge.o', snapshot/'manifest.json'


def main():
    sdk = (ROOT/'target/current-sdk').resolve()
    entry = sdk
    output = sdk/'build'/(architecture()+'-desktop')
    output.mkdir(parents=True, exist_ok=True)
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/('host/usr/lib/' + platform.machine() + '-linux-gnu')))
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH'):
        env.pop(key, None)
    def run(label, command, cwd=None):
        (output/(label+'.command.json')).write_text(json.dumps(dict(argv=list(map(str,command)),cwd=str(cwd)),indent=2)+'\n')
        with (output/(label+'.log')).open('w') as log:
            subprocess.run(list(map(str,command)), cwd=cwd, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    base, corrected_bridge, proof = allocator_inputs(entry, output, run)
    # Use the same include spelling as the cached archive's compilation:
    # assert/__FILE__ strings are part of the object, not only debug metadata.
    frg_include = entry/'build/current-allocator/frg/include'
    libc = output/'libc.a'; shutil.copyfile(base, libc)
    options = flags(recipe(entry, 'sysdeps_aluminos_glue.cpp.o'))
    obj = output/'sysdeps_aluminos_glue.cpp.o'
    run('glue', [llvm/'clang++','-I'+str(ROOT/'personality/libc/include'),'-I'+str(frg_include),*options,
        '-c',ROOT/'personality/libc/sysdeps/aluminos/glue.cpp','-o',obj],entry/f'build/{architecture()}-libc')
    # Stable allocator owners survive TCB reclamation and are reused by later
    # threads. Keep the frozen SDK immutable and replace only these two members.
    allocator_source = entry/'native-source/mlibc/options/internal/generic/allocator.cpp'
    allocator_text = allocator_source.read_text()
    start = allocator_text.index('struct MemoryPoolPackage {')
    end = allocator_text.index('constinit mlibc::lazy_eternal<MemoryAllocator>', start)
    derived_allocator = output/'allocator.cpp'
    derived_allocator.write_text(native_allocator.source(allocator_text[:start] + (HERE/'allocator-pools.inc').read_text() + '\n' + allocator_text[end:]))
    derived_sysdeps = output/'sysdeps.cpp'
    sysdeps_text = (ROOT/'personality/libc/sysdeps/aluminos/sysdeps.cpp').read_text()
    sysdeps_text = 'extern "C" void aluminos_retire_allocator_pool();\n' + sysdeps_text
    sysdeps_text = sysdeps_text.replace('    aluminos_libc_v1_ThreadExit();',
        '    aluminos_retire_allocator_pool();\n    aluminos_libc_v1_ThreadExit();')
    derived_sysdeps.write_text(sysdeps_text)
    threads_source = entry/'native-source/mlibc/options/internal/generic/threads.cpp'
    derived_threads = output/'threads.cpp'
    derived_threads.write_text(prepare_join(threads_source.read_text()))
    run('join-lifecycle', [sys.executable, HERE/'test_mlibc_join.py', '--source', threads_source,
        '--output', output/'join-tests'])
    members = [obj]
    for name, source in [('options_internal_generic_allocator.cpp.o', derived_allocator),
                         ('options_internal_generic_threads.cpp.o', derived_threads),
                         ('sysdeps_aluminos_sysdeps.cpp.o', derived_sysdeps)]:
        compile_options = flags(recipe(entry, name))
        compiled = output/name
        run('native-'+name, [llvm/'clang++', '-I'+str(HERE), '-I'+str(frg_include),
            '-I'+str(ROOT/'personality/libc/include'), *compile_options, '-c', source, '-o', compiled], entry/f'build/{architecture()}-libc')
        members.append(compiled)
    run('archive', [llvm/'llvm-ar','rDs',libc,*members])
    libc, bulk_proof = derive_bulk_read(libc, entry, output/'bulk-read', frg_include)
    (output/'allocator-pools-inputs.json').write_text(json.dumps({
        str(path): sha(path) for path in (Path(__file__), HERE/'allocator-pools.inc',
            HERE/'AllocatorPools.h', Path(native_allocator.__file__), derived_allocator, derived_sysdeps,
            allocator_source, threads_source, derived_threads, HERE/'mlibc_join.py', ROOT/'personality/libc/sysdeps/aluminos/sysdeps.cpp')
    }, indent=2)+'\n')
    shutil.copyfile(corrected_bridge, output/'allocator-bridge.o')
    from target import abi_flags
    arch = architecture()
    sysroot = sdk/'sysroots'/arch
    flags_c = [f'--target={arch}-unknown-aluminos', f'--sysroot={sysroot}', *abi_flags(),
               '-O2','-fno-pic','-fno-pie','-fno-stack-protector','-ftls-model=local-exec',
               '-ffreestanding','-D__aluminos__=1','-D_GNU_SOURCE=1',
               '-DALUMINOS_WORKLOAD_ROOT="/native/fs-qualification"','-isystem',sysroot/'usr/include']
    objects = []
    for source in [ROOT/'toolchains/ext4/filesystem_program.c',
                   *(ROOT/'apps/camera'/name for name in ('desktop.c','main.c','preview.c'))]:
        obj = output/(source.stem+'.o')
        run(source.stem, [llvm/'clang', *flags_c, '-c', source, '-o', obj])
        objects.append(obj)
    archive = output/'libdesktop.a'
    archive.unlink(missing_ok=True)
    run('desktop-archive', [llvm/'llvm-ar','rcsD',archive,*objects])
    print('Desktop runtime ready')


if __name__ == '__main__':
    main()
