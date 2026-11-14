#!/usr/bin/env python3
"""Incrementally rebuild the configured current engine through remote.sh.

Preserve the existing CPU/GPU configuration and build tree. Storage qualification
also produces an authenticated package; neither mode deploys or starts a VM.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def command(root, storage=False, cpu_browser=False, desktop=False, loop=False):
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
            '--target', 'AluminOSCurrentLoopProbe' if loop else 'AluminOSCurrentStorageProbe' if storage else 'AluminOSCurrentBrowserEntry', '--jobs', '4']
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
    if desktop:
        if values["ALUMINOS_CURRENT_GPU_PAGE"] != "ON": raise ValueError("desktop requires the configured GPU renderer")
        if "--desktop" not in argv: argv.append("--desktop")
    if cpu_browser and "--desktop" in argv: argv.remove("--desktop")
    return argv


def complete_desktop(root, invocation, selector):
    """Every desktop rebuild publishes the complete application closure."""
    environment = dict(os.environ, ALUMINOS_CURRENT_ENGINE=selector)
    result = subprocess.run([sys.executable, str(root/'toolchains/vkquake/build.py')],
                            env=environment, capture_output=True)
    (invocation/'system-applications.log').write_bytes(result.stdout+result.stderr)
    result.check_returncode()
    packages = []
    for line in result.stdout.decode().splitlines():
        if not line.startswith('{'): continue
        record = json.loads(line)
        if 'manifest' in record and 'sha256' in record: packages.append(record)
    if len(packages) != 1:
        raise ValueError('system application builder did not publish exactly one package')
    record = packages[0]
    if not Path(record['manifest']).is_absolute() or len(record['sha256']) != 64 \
            or any(c not in '0123456789abcdef' for c in record['sha256']):
        raise ValueError('invalid system package identity')
    return record


def main():
    root = Path(__file__).resolve().parents[3]
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--storage', action='store_true')
    mode.add_argument('--loop', action='store_true')
    mode.add_argument('--cpu-browser', action='store_true')
    mode.add_argument('--desktop', action='store_true')
    args = parser.parse_args()
    argv = command(root, args.storage, args.cpu_browser, args.desktop, args.loop)  # Fail before modifying a source/build tree.
    invocation = root/'target/xtask/logs'/f'run-{time.time_ns()}-{os.getpid()}'
    invocation.mkdir(parents=True, exist_ok=False)
    print('Invocation: '+str(invocation), flush=True)
    receipt = {'command': argv, 'passed': False, 'scope': 'engine compilation only; no package, deployment or guest acceptance'}
    try:
        from prepare import prepare
        prepare(root/'target/ladybird-upgrade/prepared-current')
        subprocess.run(argv, check=True)
        if args.storage or args.cpu_browser or args.desktop or args.loop:
            package = invocation/('build/loop-package' if args.loop else 'build/storage-package' if args.storage else 'build/browser-package')
            package.parent.mkdir(parents=True, exist_ok=True)
            packaging = [sys.executable, str(root/'toolchains/cxx/current/package-engine.py'),
                         '--build', str(root/'target/ladybird-upgrade/build-web'),
                         '--sdk', str(root/'target/ladybird-upgrade/current-sdk'),
                         '--entry', str(root.parent/'AluminOS-cxx-entry'),
                         '--bridge', str(root.parent/'AluminOS-libc-runtime-0058/evidence/allocator-bridge.o'),
                         '--output', str(package), '--probe', 'loop' if args.loop else 'storage' if args.storage else 'browser']
            if args.cpu_browser or args.desktop: packaging += ['--resources', str(root/'target/ladybird-upgrade/prepared-current')]
            receipt['packaging'] = packaging
            result = subprocess.run(packaging, capture_output=True)
            (invocation/'engine-package.log').write_bytes(result.stdout+result.stderr)
            result.check_returncode()
            if args.desktop:
                selector=result.stdout.decode().strip()
                receipt['system_package']=complete_desktop(root,invocation,selector)
                package=receipt['system_package']
                print(package['manifest']+'@'+package['sha256'],flush=True)
            else:
                print(result.stdout.decode(), end='', flush=True)
            receipt['scope'] = 'engine compilation and authenticated package; no guest acceptance'
        receipt['passed'] = True
    finally:
        (invocation/'engine-build.json').write_text(json.dumps(receipt, indent=2)+'\n')


if __name__ == '__main__': main()
