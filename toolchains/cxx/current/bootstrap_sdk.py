#!/usr/bin/env python3
"""Build the pinned LLVM host SDK on Mind, then run the shared target recipes.

Run on Mind: python3 toolchains/cxx/current/bootstrap_sdk.py
All downloads and build output live under target/current-sdk by default.
"""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import socket
import subprocess
import tarfile
from sdk_dependencies import build as build_dependencies


def run(*args):
    subprocess.run([str(a) for a in args], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', type=Path)
    parser.add_argument('--dependencies-only', action='store_true', help='Continue an existing runtime SDK without rebuilding LLVM/runtime')
    parser.add_argument('--jobs', type=int, default=8)
    args = parser.parse_args()
    if socket.gethostname().split('.')[0] != 'lunarempire' or platform.machine() != 'x86_64':
        parser.error('bootstrap must run on x86_64 Mind (lunarempire)')
    if not 1 <= args.jobs <= 8:
        parser.error('jobs must be 1..8')
    here = Path(__file__).resolve().parent.parent
    sdk = (args.sdk or here.parents[1] / 'target/current-sdk').resolve()
    if any(c.isspace() for c in str(sdk)):
        parser.error('SDK path must not contain whitespace')
    sdk.mkdir(parents=True, exist_ok=True)
    canonical = here.parents[1] / 'target/ladybird-upgrade/current-sdk'
    canonical.parent.mkdir(parents=True, exist_ok=True)
    if canonical.resolve() != sdk:
        if canonical.exists() or canonical.is_symlink():
            parser.error(f'Conflicting SDK at {canonical}')
        canonical.symlink_to(sdk, target_is_directory=True)
    os.environ.update(CXX_WORK=str(sdk), CXX_JOBS=str(args.jobs))
    os.environ.pop('LD_LIBRARY_PATH', None)
    os.environ['PYTHONPATH'] = str(sdk / 'host/python')
    if args.dependencies_only:
        build_dependencies(here, sdk, run)
        return
    downloads = sdk / 'downloads'
    downloads.mkdir(exist_ok=True)
    # Build host tools from the same checked LLVM release as the target runtimes.
    entries = {}
    for lock in ('artifacts.lock', 'native-artifacts.lock', 'current/host-sources.lock'):
        for line in (here / lock).read_text().splitlines():
            fields = line.split()
            if len(fields) == 4 and fields[1] == 'source':
                entries[fields[2]] = (fields[0], fields[3])
    source = sdk / 'host-source'
    source.mkdir(exist_ok=True)
    for component in ('llvm', 'cmake', 'clang', 'lld', 'libunwind'):
        name = f'{component}-19.1.1.src.tar.xz'
        if name not in entries:
            raise SystemExit(f'Missing pinned source: {name}; refusing unverified download')
        digest, url = entries[name]
        archive = downloads / name
        if not archive.exists():
            partial = archive.with_suffix('.partial')
            run('curl', '-fL', '--retry', '3', '--proto', '=https', '-o', partial, url)
            partial.rename(archive)
        with archive.open('rb') as stream:
            if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                raise SystemExit(f'Hash mismatch: {archive}')
        dest = source / f'{component}-19.1.1.src'
        if not dest.exists():
            with tarfile.open(archive) as tar:
                tar.extractall(source, filter='data')
    # LLVM release source archives require the sibling CMake module directory.
    for name in ('cmake','clang','lld','libunwind'):
        sibling = source/name
        if not sibling.exists():
            sibling.symlink_to(name+'-19.1.1.src', target_is_directory=True)
    build = sdk / 'build/host-llvm'
    run('cmake', '-G', 'Ninja', '-S', source / 'llvm-19.1.1.src', '-B', build,
        '-DCMAKE_BUILD_TYPE=Release', f'-DCMAKE_INSTALL_PREFIX={sdk}/host/usr/lib/llvm-19',
        '-DLLVM_ENABLE_PROJECTS=clang;lld', f'-DLLVM_EXTERNAL_CLANG_SOURCE_DIR={source}/clang-19.1.1.src',
        f'-DLLVM_EXTERNAL_LLD_SOURCE_DIR={source}/lld-19.1.1.src',
        '-DLLVM_TARGETS_TO_BUILD=X86', '-DLLVM_INCLUDE_TESTS=OFF', '-DLLVM_INCLUDE_BENCHMARKS=OFF')
    run('cmake', '--build', build, '--parallel', args.jobs)
    run('cmake', '--install', build)
    run(sdk / 'host/usr/lib/llvm-19/bin/clang', '--version')
    from sdk_dependencies import prepare
    prepare(here, sdk, run)
    run('python3', here / 'runtime-prepare.py')
    for script, stage in [('native.sh', 'headers'), ('runtime.sh', 'libc'),
                          ('runtime.sh', 'builtins'), ('native.sh', 'runtimes'), ('native.sh', 'deps')]:
        run('bash', here / script, stage, 'x86_64')
    build_dependencies(here, sdk, run)
    # No completion stamp until every required stage has actually succeeded.
    (sdk / 'bootstrap-runtime.complete').write_text('LLVM 19.1.1 and x86_64 runtime recipes completed\n')


if __name__ == '__main__':
    main()
