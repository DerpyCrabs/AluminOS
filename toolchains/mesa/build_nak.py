#!/usr/bin/env python3
"""Build/test upstream NAK on the host to generate and validate its bindings.

Linux winsys code is a host-test dependency only. No output from this build is
installed as an AluminOS driver; the target compiler must use the native port.
"""
import argparse
import configparser
import json
import hashlib
import os
from pathlib import Path
import shutil
import subprocess

from check_rust import cached_archive


def run(work):
    source = work / 'host-source'
    tools = work / 'host-tools'
    for package, executable, version in (('bindgen-cli', 'bindgen', '0.72.1'),
                                         ('cbindgen', 'cbindgen', '0.29.2')):
        binary = tools / 'bin' / executable
        if not binary.exists():
            subprocess.run(['cargo', 'install', '--locked', '--version', version,
                            '--jobs', '4', '--root', str(tools), package], check=True)
        actual = subprocess.check_output([str(binary), '--version'], text=True).strip()
        if actual != executable + ' ' + version:
            raise ValueError('unexpected ' + executable + ' version: ' + actual)
    # Seed exactly the upstream-pinned crates; keep Meson network fallback off.
    cache = source / 'subprojects/packagecache'
    cache.mkdir(exist_ok=True)
    for name in ('paste-1-rs', 'rustc-hash-2-rs', 'syn-2-rs',
                 'unicode-ident-1-rs', 'quote-1-rs', 'proc-macro2-1-rs'):
        config = configparser.ConfigParser()
        config.read(source / 'subprojects' / (name + '.wrap'))
        wrap = config['wrap-file']
        dependency, version = wrap['directory'].rsplit('-', 1)
        pin = {'version': version, 'url': wrap['source_url'], 'sha256': wrap['source_hash']}
        archive = cached_archive(work, dependency, pin)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != pin['sha256']:
            raise ValueError('Rust dependency SHA256 mismatch')
        shutil.copyfile(archive, cache / wrap['source_filename'])
    python = work / 'host-python/bin/python3'
    env = dict(os.environ, PATH=str(tools / 'bin') + os.pathsep + str(python.parent)
               + os.pathsep + os.environ['PATH'])
    build = work / 'nak-host-build'
    if not (build / 'build.ninja').exists():
        subprocess.run([str(python), '-m', 'mesonbuild.mesonmain', 'setup', str(build), str(source),
                        '-Dgallium-drivers=', '-Dvulkan-drivers=nouveau', '-Dplatforms=',
                        '-Dglx=disabled', '-Degl=disabled', '-Dopengl=false', '-Dgles1=disabled',
                        '-Dgles2=disabled', '-Dgbm=disabled', '-Dbuild-tests=true',
                        '-Dmesa-clc=system', '-Dllvm=disabled', '--buildtype=release',
                        '--wrap-mode=nodownload'], env=dict(env, PATH=str(work / 'host-build/src/compiler/clc')
                        + os.pathsep + str(work / 'host-build/src/compiler/spirv') + os.pathsep + env['PATH']), check=True)
    subprocess.run(['ninja', '-C', str(build), '-j4', 'src/nouveau/compiler/nak'],
                   env=env, check=True)
    subprocess.run([str(python), '-m', 'mesonbuild.mesonmain', 'test', '-C', str(build),
                    '--num-processes', '4', '--print-errorlogs', '--no-rebuild', 'nak'], env=env, check=True)
    (work / 'nak-host-result.json').write_text(json.dumps({
        'scope': 'host compiler tests only; no hardware or target Vulkan',
        'bindgen': '0.72.1', 'cbindgen': '0.29.2', 'test': 'nak', 'success': True,
    }, indent=2) + '\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    run(parser.parse_args().work.resolve())
