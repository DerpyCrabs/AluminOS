#!/usr/bin/env python3
"""Package the current JS probe and real native dependencies for scripts/remote.sh."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent))
from frg_reactivation import apply, flags
sys.path.insert(0, str(HERE))
from freeze import sha
from mlibc_bulk_read import derive as derive_bulk_read
from mlibc_join import prepare as prepare_join


def desktop_configuration(build):
    values = [line.split('=', 1)[1] for line in (build/'CMakeCache.txt').read_text().splitlines()
              if line.startswith('ALUMINOS_CURRENT_DESKTOP:')]
    if len(values) != 1 or values[0] not in ('ON', 'OFF'):
        raise ValueError('Missing or ambiguous desktop configuration; rebuild the browser entry')
    return values[0] == 'ON'


def main():
    if socket.gethostname().split('.')[0] != 'spark-a862':
        raise SystemExit('Build only on Spark2')
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('build', 'sdk', 'entry', 'bridge', 'output'):
        p.add_argument('--'+name, type=Path, required=True)
    p.add_argument("--probe", choices=("full", "services", "loop", "video", "storage", "browser"), default="full")
    p.add_argument('--resources', type=Path, help='Prepared current-source directory; package its authenticated resources')
    a = p.parse_args()
    if a.probe == 'browser' and not a.resources:
        p.error('browser entry requires authenticated resources')
    build, sdk, entry, bridge, output = (getattr(a, n).resolve() for n in ('build','sdk','entry','bridge','output'))
    desktop = desktop_configuration(build) if a.probe == 'browser' else False
    output.mkdir(parents=True, exist_ok=False)
    spec = importlib.util.spec_from_file_location('native_inputs', HERE.parent/'native-inputs.py')
    module = importlib.util.module_from_spec(spec); spec.loader.exec_module(module)
    records, _ = module.inputs(entry, bridge)
    records, proof = apply(records, entry)
    old = {r['name']: Path(r['source']) for r in records}
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'))
    def run(label, command, cwd=None):
        (output/(label+'.command.json')).write_text(json.dumps(dict(argv=list(map(str,command)),cwd=str(cwd)),indent=2)+'\n')
        with (output/(label+'.log')).open('w') as log:
            subprocess.run(list(map(str,command)), cwd=cwd, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    # Retain the verified allocator correction and rebuild our actual native
    # glue against the same mlibc internals, including new Rust host services.
    libc = output/'libc.a'; shutil.copyfile(old['libc.a'], libc)
    recorded = json.loads((ROOT/'personality/libc/native-entry/evidence/sections-x86_64/04/compile-sysdeps_aluminos_glue.cpp.o.command.json').read_text())
    options = flags([s.replace('/home/crab/Projects/AluminOS-cxx-entry',str(entry)) for s in recorded['argv']])
    obj = output/'sysdeps_aluminos_glue.cpp.o'
    run('glue', [llvm/'clang++','-I'+str(ROOT/'personality/libc/include'),'-I'+str(proof.parent/'include'),*options,
        '-c',ROOT/'personality/libc/sysdeps/aluminos/glue.cpp','-o',obj],entry/'build/x86_64-libc')
    # Stable allocator owners survive TCB reclamation and are reused by later
    # threads. Keep the frozen SDK immutable and replace only these two members.
    allocator_source = entry/'native-source/mlibc/options/internal/generic/allocator.cpp'
    allocator_text = allocator_source.read_text()
    start = allocator_text.index('struct MemoryPoolPackage {')
    end = allocator_text.index('constinit mlibc::lazy_eternal<MemoryAllocator>', start)
    derived_allocator = output/'allocator.cpp'
    derived_allocator.write_text(allocator_text[:start] + (HERE/'allocator-pools.inc').read_text() + '\n' + allocator_text[end:])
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
    replacement_objects = [obj]
    for name, source in [('options_internal_generic_allocator.cpp.o', derived_allocator),
                         ('options_internal_generic_threads.cpp.o', derived_threads),
                         ('sysdeps_aluminos_sysdeps.cpp.o', derived_sysdeps)]:
        command_file = ROOT/'personality/libc/native-entry/evidence/sections-x86_64/04'/('compile-'+name+'.command.json')
        if command_file.exists():
            command = json.loads(command_file.read_text())['argv']
        else:
            rows = json.loads((entry/'build/x86_64-libc/compile_commands.json').read_text())
            import shlex
            command = shlex.split(next(row['command'] for row in rows if row['output'] == 'libc.a.p/'+name))
        compile_options = flags([part.replace('/home/crab/Projects/AluminOS-cxx-entry', str(entry)) for part in command])
        compiled = output/name
        run('native-'+name, [llvm/'clang++', '-I'+str(HERE/'services'), '-I'+str(proof.parent/'include'),
            '-I'+str(ROOT/'personality/libc/include'), *compile_options, '-c', source, '-o', compiled], entry/'build/x86_64-libc')
        replacement_objects.append(compiled)
    run('archive', [llvm/'llvm-ar','rDs',libc,*replacement_objects])
    libc, bulk_proof = derive_bulk_read(libc, entry, output/'bulk-read', proof.parent/'include')
    (output/'allocator-pools-inputs.json').write_text(json.dumps({
        str(path): sha(path) for path in (Path(__file__), HERE/'allocator-pools.inc',
            HERE/'services/AllocatorPools.h', derived_allocator, derived_sysdeps,
            allocator_source, threads_source, derived_threads, HERE/'mlibc_join.py', ROOT/'personality/libc/sysdeps/aluminos/sysdeps.cpp')
    }, indent=2)+'\n')
    probe_archive = {'full': 'libAluminOSCurrentJSProbe.a', 'services': 'libAluminOSCurrentServiceProbe.a', 'loop': 'libAluminOSCurrentLoopProbe.a', 'video': 'libAluminOSCurrentVideoProbe.a', 'storage':'libAluminOSCurrentStorageProbe.a', 'browser':'libAluminOSCurrentBrowserEntry.a'}[a.probe]
    archives = [build/probe_archive, build/'libAluminOSNativeEventLoop.a', build/'AK/liblagom-ak.a']
    skia = [line.split('=', 1)[1] for line in (build/'CMakeCache.txt').read_text().splitlines()
            if line.startswith('ALUMINOS_CURRENT_SKIA_BUILD:')]
    if len(skia) > 1: raise ValueError('Ambiguous Skia configuration')
    if skia and skia[0]:
        if not Path(skia[0]).is_absolute(): raise ValueError('Skia build must be absolute')
        archives += [build/'libAluminOSCurrentCompositor.a', Path(skia[0])/'libskia.a']
        if a.probe == 'full' or (a.probe == 'browser' and desktop):
            archives.append(build/'libAluminOSCurrentGPU.a')
    if 'ALUMINOS_CURRENT_BROWSER:UNINITIALIZED=ON' in (build/'CMakeCache.txt').read_text() or 'ALUMINOS_CURRENT_BROWSER:BOOL=ON' in (build/'CMakeCache.txt').read_text():
        archives += [build/'libAluminOSCurrentWebContent.a',build/'libAluminOSCurrentImageDecoders.a']
        archives += [sdk/'sysroots/x86_64/usr/lib'/n for n in ('libavif.a','libdav1d.a','libwebp.a','libwebpdecoder.a','libwebpdemux.a','libwebpmux.a','libsharpyuv.a','libSDL3.a')]
    archives += sorted(build.glob('Libraries/*/liblagom-*.a'))
    archives += [build/'deps/simdutf/src/libsimdutf.a',build/'deps/zmij/libzmij.a']
    receipt=build/'native-runtime.json'
    data=json.loads(receipt.read_text())
    if data.get('exit_code') != 0:raise ValueError('native Rust closure build failed')
    outputs=[Path(p) for p in data['artifacts']['aluminos_native_runtime'] if p.endswith('.a')]
    if len(outputs)!=1:raise ValueError('missing or ambiguous native Rust closure')
    archives.extend(outputs)
    archives += [sdk/'sysroots/x86_64/usr/lib'/n for n in ('libicui18n.a','libicuuc.a','libicudata.a','libcrypto.a','libtommath.a','libc++.a','libc++abi.a')]
    if (build/'Libraries/LibGfx/liblagom-gfx.a').exists():
        archives += [sdk/'sysroots/x86_64/usr/lib'/n for n in ('libpsl.a','libpng16.a','libjpeg.a','libz.a',
            'libharfbuzz.a','libwoff2dec.a','libwoff2common.a','libbrotlidec.a','libbrotlicommon.a',
            'libfontconfig.a','libfreetype.a','libexpat.a')]
    if (build/'Libraries/LibWeb/liblagom-web.a').exists():
        archives += [sdk/'sysroots/x86_64/usr/lib'/n for n in
            ('libxml2.a','libsqlite3.a','libssl.a','libavcodec.a','libavutil.a','libswresample.a')]
    archives += [libc, old['allocator-bridge.o']]
    data={'schema':1,'kind':'aluminos-current-js-x86_64','inputs':[dict(name=p.name,source=str(p),sha256=sha(p)) for p in archives], 'allocator_proof':str(proof), 'bulk_read_proof':dict(source=str(bulk_proof), sha256=sha(bulk_proof), archive_sha256=sha(libc))}
    data['entry'] = 'ext4-profile' if a.probe == 'storage' else 'browser' if a.probe == 'browser' else 'probe'
    if a.probe == 'browser':
        data['presentation'] = 'gpu' if desktop else 'cpu'
    if a.resources:
        from resources import build as build_resources
        resource_dir = output/'resources'
        resource_manifest = build_resources(a.resources.resolve(), resource_dir)
        data['resources'] = dict(source=str(resource_dir/'resources.tar'), sha256=resource_manifest['sha256'])
    manifest=output/'manifest.json'; manifest.write_text(json.dumps(data,indent=2)+'\n')
    print(str(manifest)+'@'+sha(manifest))


if __name__ == '__main__':main()
