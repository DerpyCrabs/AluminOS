#!/usr/bin/env python3
"""Build an isolated native Ganesh/Vulkan archive from the prepared CPU SDK.

This does not install or replace the working raster SDK. Runtime integration
must supply Skia's VulkanMemoryAllocator explicitly (VMA is not bundled here).
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
from build_target import verify_machines


def profile(text):
    values = {}
    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        key, value = line.split('=', 1)
        values[key.strip()] = json.loads(value)
    if (values.get('target_os'), values.get('target_cpu')) != ('aluminos', 'x64'):
        raise ValueError('Skia requires the native x86_64 profile')
    if values.get('is_component_build') is not False:
        raise ValueError('Skia must be static')
    for key in ('cc', 'cxx', 'ar'):
        if not Path(values.get(key, '')).is_absolute():
            raise ValueError('explicit SDK tool path required: ' + key)
    values.update(skia_enable_ganesh=True, skia_use_vulkan=True,
                  skia_enable_graphite=False, skia_use_gl=False,
                  skia_use_vma=False, skia_enable_spirv_validation=False)
    return values


def run(work, sdk):
    if socket.gethostname().split('.')[0] != 'spark-a862':
        raise ValueError('native Skia SDK is hosted on Spark 2')
    source = sdk/'native-source/skia'
    original = sdk/'build/x86_64-skia-fonts/args.gn'
    args = profile(original.read_text())
    build = work/'skia-vulkan'
    build.mkdir(parents=True, exist_ok=True)
    text = ''.join(f'{k} = {json.dumps(v)}\n' for k, v in args.items())
    path = build/'args.gn'
    if not path.exists() or path.read_text() != text:
        path.write_text(text)
    env = os.environ.copy()
    env['LD_LIBRARY_PATH'] = str(sdk/'host/usr/lib/aarch64-linux-gnu')
    env['PYTHONPATH'] = str(sdk/'host/python')
    env['PATH'] = str(sdk/'host/python/bin') + ':' + env.get('PATH', '')
    subprocess.run([str(sdk/'host-browser/bin/gn'), 'gen', str(build)], cwd=source, env=env, check=True)
    subprocess.run([str(sdk/'host/python/bin/ninja'), '-C', str(build), '-j', '4', 'skia'], env=env, check=True)
    here=Path(__file__).resolve().parent
    host_test=build/'allocator-host-test'
    subprocess.run(['c++','-std=c++20','-DSK_RELEASE','-DSK_USE_INTERNAL_VULKAN_HEADERS',
        '-I'+str(source),'-I'+str(source/'include/third_party/vulkan'),'-I'+str(here),
        str(here/'fixtures/skia/allocator.cpp'),'-o',str(host_test)],check=True)
    subprocess.run([str(host_test)],check=True)
    # Compile against the exact pinned Skia headers and native C++ driver.
    subprocess.run([args['cxx'],'-std=c++20','-O2','-DSK_GANESH','-DSK_VULKAN','-DSK_RELEASE',
        '-DSK_USE_INTERNAL_VULKAN_HEADERS','-I'+str(source),
        '-I'+str(source/'include/third_party/vulkan'),'-I'+str(here),
        '-c',str(here/'skia_native_probe.cpp'),'-o',str(build/'skia_native_probe.o')],env=env,check=True)
    archive = build/'libskia.a'
    tools = sdk/'host/usr/lib/llvm-19/bin'
    def output(command):
        return subprocess.check_output([str(x) for x in command], env=env, text=True)
    members = output([tools/'llvm-ar', 't', archive]).splitlines()
    verify_machines(output([tools/'llvm-readelf', '-h', archive]), len(members))
    symbols = output([tools/'llvm-nm', '--defined-only', '--demangle', archive])
    if 'GrDirectContexts::MakeVulkan(' not in symbols:
        raise ValueError('Ganesh Vulkan implementation missing')
    sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    (build/'manifest.json').write_text(json.dumps({
        'archive':str(archive), 'archive_sha256':sha(archive), 'members':len(members),
        'cpu_profile':str(original), 'cpu_profile_sha256':sha(original),
        'args':args, 'source':str(source), 'license_sha256':sha(source/'LICENSE'),
        'runtime_verified':False, 'allocator':'caller-supplied VulkanMemoryAllocator',
    }, indent=2)+'\n')
    print('Native Skia Ganesh/Vulkan archive built; runtime qualification pending.', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--sdk', type=Path, default=Path.home()/'Projects/AluminOS-cxx-entry')
    args = parser.parse_args()
    run(args.work.resolve(), args.sdk.resolve())
