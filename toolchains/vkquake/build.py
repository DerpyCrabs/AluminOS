#!/usr/bin/env python3
"""Build the pinned game's native archive using the current AluminOS SDK."""
import hashlib
import importlib.util
import json
import os
import platform
from pathlib import Path
import subprocess
import sys
import time
import tempfile

from prepare import reconcile, source_archive

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT/"toolchains/cxx/current"))
from target import architecture, abi_flags


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    here = Path(__file__).parent
    runtime = os.environ.get('ALUMINOS_CURRENT_ENGINE')
    if runtime:
        from package import runtime_inputs
        manifest, separator, digest = runtime.rpartition('@')
        if not separator:
            raise ValueError('current runtime requires manifest@sha256')
        runtime_inputs(manifest, digest)
    pin = json.loads((here/'source.json').read_text())
    work = ROOT/'target/vkquake-port'
    work.mkdir(parents=True, exist_ok=True)
    invocation = ROOT/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    invocation.mkdir(parents=True)
    print('Invocation: '+str(invocation), flush=True)
    archive = source_archive(ROOT, pin)
    source = work/pin['revision']
    patch=here/'native-build.patch'
    patches=reconcile(archive,source,pin,[patch,here/'benchmark.patch',here/'lifecycle.patch',here/'pipeline-cache.patch',here/'mimalloc-native.patch'])
    benchmark_sha=patches['benchmark_patch_sha256']
    lifecycle_sha=patches['lifecycle_patch_sha256']
    sdk = ROOT/'target/ladybird-upgrade/current-sdk'
    spec = importlib.util.spec_from_file_location('native_sdl_build', ROOT/'toolchains/sdl/build.py')
    native_sdl_build = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(native_sdl_build)
    sdl = native_sdl_build.build(ROOT, sdk, invocation)
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    sysroot = sdk/f'sysroots/{architecture()}'
    env = dict(os.environ, PATH=os.pathsep.join((str(sdk/'link-driver'), str(sdk/'host/python/bin'), os.environ.get('PATH', ''))),
               ALUMINOS_LLVM=str(llvm), LD_LIBRARY_PATH=str(sdk/('host/usr/lib/' + platform.machine() + '-linux-gnu')),
               PYTHONPATH=str(sdk/'host/python'), PKG_CONFIG_SYSROOT_DIR=str(sysroot),
               PKG_CONFIG_LIBDIR=str(sysroot/'usr/lib/pkgconfig'), PKG_CONFIG_PATH='')
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH',
                'CFLAGS', 'CPPFLAGS', 'CXXFLAGS', 'LDFLAGS', 'CC', 'CXX'):
        env.pop(key, None)
    from host_tools import environment as shader_environment
    env = shader_environment(ROOT, env)
    resource = subprocess.check_output([str(llvm/'clang'), '-print-resource-dir'], env=env, text=True).strip()
    flags = [f'--target={architecture()}-unknown-aluminos', '--sysroot='+str(sysroot),
             '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie',
             '-funwind-tables', '-ftls-model=local-exec', '-D__aluminos__=1', '-D_GNU_SOURCE=1',
             '-nostdinc', '-isystem', str(sysroot/'usr/include'), '-isystem', resource+'/include',
             *abi_flags()]
    cross = work/'native.ini'
    cross.write_text('\n'.join([
        '[binaries]', 'c = '+repr([str(llvm/'clang'), *flags]),
        'ar = '+repr(str(llvm/'llvm-ar')), "pkg-config = '/usr/bin/pkg-config'",
        '[host_machine]', "system = 'aluminos'", f"cpu_family = '{architecture()}'",
        f"cpu = '{architecture()}'", "endian = 'little'", '[properties]', 'needs_exe_wrapper = true',
        'aluminos_sdl = '+repr(str(sdl)),
        '[built-in options]', "default_library = 'static'", 'b_staticpic = false',
        "c_link_args = ['-nostdlib', '-static', '-fuse-ld=lld', '-Wl,-e,main']",
    ])+'\n')
    build = work/'native-build'
    setup = [sys.executable, '-m', 'mesonbuild.mesonmain', 'setup']
    if (build/'meson-private/coredata.dat').exists():
        setup += ['--reconfigure']
    commands = [setup+[str(build), str(source), '--cross-file', str(cross),
                       '--wrap-mode=nodownload', '-Duse_sdl3=enabled', '-Ddo_userdirs=enabled'],
                ['ninja', '-C', str(build), '-j8'],
                [str(llvm/'clang'), *flags, '-O2', '-c', str(here/'entry.c'), '-o', str(work/'entry.o')]]
    camera_objects = []
    for name in ('main', 'preview', 'desktop'):
        obj = work / f'camera-{name}.o'
        commands.append([str(llvm/'clang'), *flags, '-O2', '-Dmain=camera_main',
                         '-I'+str(sdl/'include'), '-c', str(ROOT/'apps/camera'/f'{name}.c'), '-o', str(obj)])
        camera_objects.append(str(obj))
    camera_archive = work/'libAluminOSCamera.a'
    commands.append([str(llvm/'llvm-ar'), 'rcs', str(camera_archive), *camera_objects])
    receipt = dict(source=pin, mimalloc_native_patch_sha256=patches['mimalloc-native_patch_sha256'], pipeline_cache_patch_sha256=patches['pipeline-cache_patch_sha256'], lifecycle_patch_sha256=lifecycle_sha, benchmark_patch_sha256=benchmark_sha, patch_sha256=sha(patch), entry_sha256=sha(here/'entry.c'), steps=[],
                   scope='native archive only; runtime and presentation not yet qualified')
    for index, command in enumerate(commands):
        log = invocation/f'build-{index}.log'
        with log.open('w') as output:
            status = subprocess.run(command, env=env, stdout=output, stderr=subprocess.STDOUT).returncode
        receipt['steps'].append(dict(command=command, exit_code=status, log=str(log)))
        (invocation/'result.json').write_text(json.dumps(receipt, indent=2)+'\n')
        print(json.dumps(receipt['steps'][-1]), flush=True)
        if status:
            raise SystemExit(status)
    # Meson uses thin archives for incremental builds. Publish a regular archive
    # so the final image never depends on object paths in this runner's tree.
    published = work/'libAluminOSVkQuake.a'
    pending = work/'libAluminOSVkQuake.pending.a'
    pending.unlink(missing_ok=True)
    subprocess.run([str(llvm/'llvm-ar'), '-M'], env=env, check=True, text=True,
                   input=f'CREATE {pending}\nADDLIB {build / "libvkquake.a"}\nADDMOD {work / "entry.o"}\nSAVE\nEND\n')
    pending.replace(published)
    receipt['archive'] = dict(path=str(published), sha256=sha(published))
    if runtime:
        from package import package
        manifest, separator, digest = runtime.rpartition('@')
        if not separator:
            raise ValueError('current runtime requires manifest@sha256')
        packaged = package(Path(manifest), digest, published, sdl/'lib/libSDL3.a',
                           invocation/'package', camera_archive, dict(source=pin, mimalloc_native_patch_sha256=patches['mimalloc-native_patch_sha256'], patch_sha256=sha(patch), benchmark_patch_sha256=benchmark_sha,
                                                      pipeline_cache_patch_sha256=patches['pipeline-cache_patch_sha256'], lifecycle_patch_sha256=lifecycle_sha, entry_sha256=sha(here/'entry.c')))
        receipt['package'] = dict(manifest=str(packaged), sha256=sha(packaged))
        print(json.dumps(receipt['package']), flush=True)
    (invocation/'result.json').write_text(json.dumps(receipt, indent=2)+'\n')


if __name__ == '__main__':
    main()
