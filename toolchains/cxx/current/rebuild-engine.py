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
from target import architecture


def command(root, storage=False, cpu_browser=False, desktop=False, loop=False):
    work = root/'target/ladybird-upgrade'
    build = work/'build-web'
    # The source recipe owns configuration, never a previous machine's cache.
    # CMake reconciles this same profile on first and incremental builds.
    argv = [sys.executable, str(root/'toolchains/cxx/current/build-engine.py'),
            '--sources', str(work/'prepared-current'), '--sdk', str(work/'current-sdk'),
            '--work', str(build), '--rust-work', str(work/'rust-recipe'),
            '--target', 'AluminOSCurrentLoopProbe' if loop else 'AluminOSCurrentStorageProbe' if storage else 'AluminOSCurrentBrowserEntry',
            '--jobs', str(os.cpu_count() or 8), '--graphics', '--web', '--page', '--gpu-page', '--browser',
            '--skia-build', str(work/'build-skia')]
    if not cpu_browser:
        argv.append('--desktop')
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


def build_engine_package(root, invocation, argv, args, receipt):
    from prepare import prepare
    prepare(root/'target/ladybird-upgrade/prepared-current')
    subprocess.run([sys.executable, str(root/'toolchains/cxx/current/build-skia.py'),
                    '--sources', str(root/'target/ladybird-upgrade/prepared-current'),
                    '--sdk', str(root/'target/ladybird-upgrade/current-sdk'),
                    '--work', str(root/'target/ladybird-upgrade/build-skia')], check=True)
    subprocess.run(argv, check=True)
    if args.storage or args.cpu_browser or args.desktop or args.loop:
        package = invocation/('build/loop-package' if args.loop else 'build/storage-package' if args.storage else 'build/browser-package')
        package.parent.mkdir(parents=True, exist_ok=True)
        packaging = [sys.executable, str(root/'toolchains/cxx/current/package-engine.py'),
                     '--build', str(root/'target/ladybird-upgrade/build-web'),
                     '--sdk', str(root/'target/ladybird-upgrade/current-sdk'),
                     '--output', str(package), '--probe', 'loop' if args.loop else 'storage' if args.storage else 'browser']
        if args.cpu_browser or args.desktop: packaging += ['--resources', str(root/'target/ladybird-upgrade/prepared-current')]
        receipt['packaging'] = packaging
        result = subprocess.run(packaging, capture_output=True)
        (invocation/'engine-package.log').write_bytes(result.stdout+result.stderr)
        result.check_returncode()
        return result.stdout.decode().strip()
    return None


def desktop_browser_package(root, produce, command_identity):
    # This is a dependency of the ordinary complete desktop build, never an
    # alternative machine image. Game edits still rebuild the merged closure.
    sys.path.insert(0, str(root/'scripts'))
    from build_stage import outputs, stage
    sdk=root/'target/current-sdk'
    dependency=outputs([sdk/'bootstrap-runtime.complete',sdk/'sysroots',sdk/'host',
                        sdk/'host-browser',sdk/'link-driver',sdk/f'build/{architecture()}-libc/libc.a'])
    if dependency is None: raise RuntimeError('desktop browser SDK is incomplete')
    if '--jobs' in command_identity:
        index = command_identity.index('--jobs')
        command_identity = command_identity[:index] + command_identity[index + 2:]
    return stage(root/'target/system'/os.environ.get('ALUMINOS_MACHINE', 'mind')/'stages/browser.json',
        [root/'toolchains/cxx', root/'toolchains/git', root/'toolchains/ext4/filesystem_program.c',root/'personality/libc/bridge',
         root/'personality/libc/runtime/bridge',root/'personality/libc/include',
         root/'personality/libc/sysdeps',root/'personality/libc/browser/include',
         root/'personality/browser-shell',
         root/'scripts/build_stage.py'], produce,
        lambda value: [Path(value.rsplit('@',1)[0]).parent],
        dependency=dict(command=command_identity, arch=architecture(), sdk=dependency),
        ignored_sources=[root/'toolchains/cxx/current/freeze.py',
                         root/'toolchains/cxx/current/test_freeze.py'])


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
        if args.desktop:
            selector = desktop_browser_package(root, lambda: build_engine_package(
                root, invocation, argv, args, receipt), argv)
            receipt['system_package'] = complete_desktop(root, invocation, selector)
            package = receipt['system_package']
            print(package['manifest']+'@'+package['sha256'], flush=True)
        else:
            selector = build_engine_package(root, invocation, argv, args, receipt)
            if selector is not None: print(selector, flush=True)
        if selector is not None:
            receipt['scope'] = 'engine compilation and authenticated package; no guest acceptance'
        receipt['passed'] = True
    finally:
        (invocation/'engine-build.json').write_text(json.dumps(receipt, indent=2)+'\n')


if __name__ == '__main__': main()
