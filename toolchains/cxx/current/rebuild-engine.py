#!/usr/bin/env python3
"""Incrementally rebuild the configured current engine through remote.sh.

Preserve the existing CPU/GPU configuration and build tree. This does not package,
deploy or start a VM; a new authenticated package is required after rebuilding.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def command(root):
    work = root/'target/ladybird-upgrade'
    build = work/'build-web'
    values = {}
    for line in (build/'CMakeCache.txt').read_text().splitlines():
        if not line or line.startswith(('#', '//')) or '=' not in line or ':' not in line.split('=', 1)[0]:
            continue
        key, value = line.split('=', 1)
        key = key.split(':', 1)[0]
        if key in values: raise ValueError('duplicate engine cache key: '+key)
        values[key] = value
    for key, path in {
        'LADYBIRD_SOURCE_DIR': work/'prepared-current/ladybird',
        'ALUMINOS_CURRENT_DEPS': work/'prepared-current',
        'ALUMINOS_CURRENT_SDK': work/'current-sdk',
        'ALUMINOS_RUST_WORK': work/'rust-recipe',
        'CMAKE_TOOLCHAIN_FILE': root/'toolchains/cxx/cmake/aluminos.cmake',
    }.items():
        if values.get(key) != str(path): raise ValueError('unrecognized engine input: '+key)
    if values.get('CMAKE_BUILD_TYPE') != 'Release': raise ValueError('engine must use Release configuration')
    argv = [sys.executable, str(root/'toolchains/cxx/current/build-engine.py'),
            '--sources', str(work/'prepared-current'), '--sdk', str(work/'current-sdk'),
            '--work', str(build), '--rust-work', str(work/'rust-recipe'),
            '--target', 'AluminOSCurrentBrowserEntry', '--jobs', '4']
    for key, flag in [('GRAPHICS', 'graphics'), ('WEB', 'web'), ('PAGE', 'page'),
                      ('GPU_PAGE', 'gpu-page'), ('BROWSER', 'browser'), ('DESKTOP', 'desktop')]:
        value = values.get('ALUMINOS_CURRENT_'+key)
        if value not in ('ON', 'OFF'): raise ValueError('missing engine configuration: '+key)
        if key in ('GRAPHICS', 'WEB', 'PAGE', 'BROWSER') and value != 'ON': raise ValueError('configured tree is not a browser build')
        if value == 'ON': argv.append('--'+flag)
    if values['ALUMINOS_CURRENT_GPU_PAGE'] == 'ON':
        if values.get('ALUMINOS_CURRENT_SKIA_BUILD') != str(work/'build-skia'): raise ValueError('unrecognized Skia input')
        argv.extend(['--skia-build', str(work/'build-skia')])
    elif values['ALUMINOS_CURRENT_DESKTOP'] == 'ON':
        raise ValueError('desktop requires GPU configuration')
    return argv


def main():
    root = Path(__file__).resolve().parents[3]
    argv = command(root)  # Fail before modifying a source/build tree.
    invocation = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    invocation.mkdir(parents=True, exist_ok=False)
    print('Invocation: '+str(invocation), flush=True)
    receipt = {'command': argv, 'passed': False, 'scope': 'engine compilation only; no package, deployment or guest acceptance'}
    try:
        from prepare import prepare
        prepare(root/'target/ladybird-upgrade/prepared-current')
        subprocess.run(argv, check=True)
        receipt['passed'] = True
    finally:
        (invocation/'engine-build.json').write_text(json.dumps(receipt, indent=2)+'\n')


if __name__ == '__main__': main()
