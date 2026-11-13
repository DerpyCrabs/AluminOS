#!/usr/bin/env python3
"""Build the pinned game's native archive using the current AluminOS SDK."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import tempfile

from prepare import prepare, apply_patches

ROOT = Path(__file__).resolve().parents[2]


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
    archive = work/'vkquake.tar.gz'
    if not archive.exists():
        download = archive.with_suffix('.download')
        subprocess.run(['curl', '-fL', '--max-time', '120', pin['url'], '-o', str(download)], check=True)
        if sha(download) != pin['sha256']:
            raise ValueError('vkQuake download checksum mismatch')
        download.replace(archive)
    if sha(archive) != pin['sha256']:
        raise ValueError('vkQuake archive checksum mismatch')
    source = work/pin['revision']
    if not source.exists():
        prepare(archive, source, pin)
    # Restore adapted files from the authenticated archive before applying the
    # current platform patch. Preserve mtimes of unchanged files for Ninja.
    import tarfile
    patch = here/'native-build.patch'
    adapted_files = ('meson.build', 'Quake/arch_def.h', 'Quake/sys_sdl_unix.c')
    with tempfile.TemporaryDirectory(prefix='.patch-', dir=work) as stage:
        with tarfile.open(archive) as tar:
            for name in adapted_files:
                destination = Path(stage)/name
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(tar.extractfile('vkQuake-'+pin['revision']+'/'+name).read())
        subprocess.run(['patch', '--batch', '--silent', '-p1', '--input='+str(patch)],
                       cwd=stage, check=True)
        for name in adapted_files:
            data = (Path(stage)/name).read_bytes()
            destination = source/name
            if destination.read_bytes() != data:
                destination.write_bytes(data)
    patches=apply_patches(archive,source,pin)
    benchmark_sha=patches['benchmark_patch_sha256']
    lifecycle_sha=patches['lifecycle_patch_sha256']
    sdk = ROOT/'target/ladybird-upgrade/current-sdk'
    spec = importlib.util.spec_from_file_location('native_sdl_build', ROOT/'toolchains/sdl/build.py')
    native_sdl_build = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(native_sdl_build)
    sdl = native_sdl_build.build(ROOT, sdk, invocation)
    llvm = sdk/'host/usr/lib/llvm-19/bin'
    sysroot = sdk/'sysroots/x86_64'
    env = dict(os.environ, PATH=str(sdk/'link-driver')+':'+os.environ['PATH'],
               ALUMINOS_LLVM=str(llvm), LD_LIBRARY_PATH=str(sdk/'host/usr/lib/aarch64-linux-gnu'),
               PYTHONPATH=str(sdk/'host/python'), PKG_CONFIG_SYSROOT_DIR=str(sysroot),
               PKG_CONFIG_LIBDIR=str(sysroot/'usr/lib/pkgconfig'), PKG_CONFIG_PATH='')
    for key in ('CPATH', 'C_INCLUDE_PATH', 'CPLUS_INCLUDE_PATH', 'LIBRARY_PATH',
                'CFLAGS', 'CPPFLAGS', 'CXXFLAGS', 'LDFLAGS', 'CC', 'CXX'):
        env.pop(key, None)
    resource = subprocess.check_output([str(llvm/'clang'), '-print-resource-dir'], env=env, text=True).strip()
    flags = ['--target=x86_64-unknown-aluminos', '--sysroot='+str(sysroot),
             '-ffreestanding', '-fno-stack-protector', '-fno-pic', '-fno-pie',
             '-funwind-tables', '-ftls-model=local-exec', '-D__aluminos__=1', '-D_GNU_SOURCE=1',
             '-nostdinc', '-isystem', str(sysroot/'usr/include'), '-isystem', resource+'/include',
             '-mno-red-zone', '-mcmodel=kernel', '-march=x86-64']
    cross = work/'native.ini'
    cross.write_text('\n'.join([
        '[binaries]', 'c = '+repr([str(llvm/'clang'), *flags]),
        'ar = '+repr(str(llvm/'llvm-ar')), "pkg-config = '/usr/bin/pkg-config'",
        '[host_machine]', "system = 'aluminos'", "cpu_family = 'x86_64'",
        "cpu = 'x86_64'", "endian = 'little'", '[properties]', 'needs_exe_wrapper = true',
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
    receipt = dict(source=pin, lifecycle_patch_sha256=lifecycle_sha, benchmark_patch_sha256=benchmark_sha, patch_sha256=sha(patch), entry_sha256=sha(here/'entry.c'), steps=[],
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
                           invocation/'package', dict(source=pin, patch_sha256=sha(patch), benchmark_patch_sha256=benchmark_sha,
                                                      lifecycle_patch_sha256=lifecycle_sha, entry_sha256=sha(here/'entry.c')))
        receipt['package'] = dict(manifest=str(packaged), sha256=sha(packaged))
        print(json.dumps(receipt['package']), flush=True)
    (invocation/'result.json').write_text(json.dumps(receipt, indent=2)+'\n')


if __name__ == '__main__':
    main()
