#!/usr/bin/env python3
"""Build the pinned host SDK and the selected target ABI.

Run on a build runner: python3 toolchains/cxx/current/bootstrap_sdk.py
All downloads and build output live under target/current-sdk by default.
"""
import argparse
import hashlib
import os
from pathlib import Path
import platform
from target import architecture
import subprocess
import sys
import tarfile
from sdk_dependencies import build as build_dependencies


def run(*args):
    subprocess.run([str(a) for a in args], check=True)


def build_host_compiler(here, sdk, downloads, jobs):
    # Host binaries are selected by host ABI, never by the guest architecture.
    # The checked catalog currently has ARM packages; other hosts use LLVM source.
    packages = [line.split() for line in (here/'artifacts.lock').read_text().splitlines()
                if len(line.split()) == 4 and line.split()[1] == 'deb'
                and ('_' + {'aarch64': 'arm64', 'x86_64': 'amd64'}[platform.machine()] + '.deb') in line.split()[3]]
    if packages:
        for digest, _, name, url in packages:
            archive = downloads/name
            if not archive.exists():
                pending = archive.with_suffix('.partial')
                run('curl', '-fL', '--retry', '3', '--proto', '=https', '-o', pending, url)
                pending.rename(archive)
            with archive.open('rb') as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != digest:
                    raise ValueError('Host compiler package checksum mismatch: '+name)
            run('dpkg-deb', '-x', archive, sdk/'host')
        os.environ['LD_LIBRARY_PATH'] = str(sdk/f'host/usr/lib/{platform.machine()}-linux-gnu')
    else:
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
            '-DLLVM_TARGETS_TO_BUILD='+{'x86_64': 'X86', 'aarch64': 'AArch64'}[platform.machine()], '-DLLVM_INCLUDE_TESTS=OFF', '-DLLVM_INCLUDE_BENCHMARKS=OFF')
        run('cmake', '--build', build, '--parallel', jobs)
        run('cmake', '--install', build)
        run(sdk / 'host/usr/lib/llvm-19/bin/clang', '--version')


def ensure_host_compiler(here, sdk, jobs):
    # Compiler cache depends on compiler inputs, not target libraries, apps or
    # dispatcher edits. The installed SDK is separate from its Ninja work tree.
    sys.path.insert(0, str(here.parents[1]/'scripts'))
    from build_stage import stage
    host = platform.machine()
    backend = {'x86_64': 'X86', 'aarch64': 'AArch64'}[host]
    pins = []
    for lock in ('artifacts.lock', 'native-artifacts.lock', 'current/host-sources.lock'):
        for line in (here/lock).read_text().splitlines():
            fields = line.split()
            if len(fields) != 4: continue
            digest, kind, name, url = fields
            if (kind == 'source' and name in [f'{part}-19.1.1.src.tar.xz' for part in ('llvm','cmake','clang','lld','libunwind')]) or (kind == 'deb' and ('_'+{'aarch64':'arm64','x86_64':'amd64'}[host]+'.deb') in url):
                pins.append((name, digest))
    profile = dict(version='19.1.1', host=host, targets=[backend], projects=['clang','lld'],
                   build_type='Release', tests=False, benchmarks=False, sources=[list(pin) for pin in sorted(set(pins))])
    receipt = sdk/'build/host-compiler.json'
    prior_receipt = receipt.exists()
    def produce():
        compiler = sdk/'host/usr/lib/llvm-19/bin'
        stamp = sdk/'bootstrap-runtime.complete'
        # Adopt the previous successful SDK once, without rebuilding installed
        # LLVM merely because the outer build-stage schema changed.
        # Bindgen loads libclang's C ABI from the same LLVM installation.
        has_libclang = any(path.is_file() for name in ('libclang.so*', 'libclang-19.so*')
                           for path in (compiler.parent/'lib').glob(name))
        if not prior_receipt and has_libclang and stamp.exists() and stamp.read_text().strip() == f'LLVM 19.1.1 and {host} runtime recipes completed' and all((compiler/name).is_file() for name in ('clang','clang++','llvm-ar','llvm-nm','llvm-readelf','ld.lld')):
            env = dict(os.environ, LD_LIBRARY_PATH=str(sdk/f'host/usr/lib/{host}-linux-gnu'))
            version = subprocess.check_output([compiler/'clang', '--version'], env=env, text=True)
            targets = subprocess.check_output([compiler/'clang', '--print-targets'], env=env, text=True)
            target = 'x86-64' if host == 'x86_64' else 'aarch64'
            if 'clang version 19.1.1' in version and any(line.strip().startswith(target+' ') for line in targets.splitlines()):
                print('Reuse installed native LLVM 19.1.1: '+host, flush=True)
                return profile
        build_host_compiler(here, sdk, sdk/'downloads', jobs)
        return profile
    stage(receipt, [], produce, lambda _: [sdk/'host/usr'], dependency=profile)


def select_sdk(target, requested=None):
    default = target / 'current-sdk'
    legacy = target / 'ladybird-upgrade/current-sdk'
    sdk = (requested or default).resolve()
    if any(c.isspace() for c in str(sdk)):
        raise ValueError('SDK path must not contain whitespace')
    if requested is None and legacy.is_dir() and not legacy.is_symlink() and not default.is_symlink():
        # Older runners keep their populated SDK at the legacy path. Only an
        # empty bootstrap directory can be replaced without losing artifacts.
        if default.is_dir() and not any(default.iterdir()):
            default.rmdir()
        if not default.exists():
            default.symlink_to(legacy, target_is_directory=True)
            return legacy.resolve()
    legacy.parent.mkdir(parents=True, exist_ok=True)
    if legacy.resolve() != sdk and (legacy.exists() or legacy.is_symlink()):
        raise ValueError(f'Conflicting SDK at {legacy}')
    sdk.mkdir(parents=True, exist_ok=True)
    if legacy.resolve() != sdk:
        legacy.symlink_to(sdk, target_is_directory=True)
    return sdk


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sdk', type=Path)
    parser.add_argument('--dependencies-only', action='store_true', help='Continue an existing runtime SDK without rebuilding LLVM/runtime')
    parser.add_argument('--jobs', type=int, default=8)
    args = parser.parse_args()
    arch = architecture()
    if not 1 <= args.jobs <= 8:
        parser.error('jobs must be 1..8')
    here = Path(__file__).resolve().parent.parent
    try:
        sdk = select_sdk(here.parents[1] / 'target', args.sdk)
    except ValueError as error:
        parser.error(str(error))
    os.environ.update(CXX_WORK=str(sdk), CXX_JOBS=str(args.jobs))
    os.environ.pop('LD_LIBRARY_PATH', None)
    os.environ['PYTHONPATH'] = str(sdk / 'host/python')
    if args.dependencies_only:
        build_dependencies(here, sdk, run)
        return
    downloads = sdk / 'downloads'
    downloads.mkdir(exist_ok=True)
    ensure_host_compiler(here, sdk, args.jobs)
    from sdk_dependencies import prepare
    prepare(here, sdk, run)
    run('python3', here / 'runtime-prepare.py')
    for script, stage in [('native.sh', 'headers'), ('runtime.sh', 'libc'),
                          ('runtime.sh', 'builtins'), ('native.sh', 'runtimes'), ('native.sh', 'deps')]:
        run('bash', here / script, stage, arch)
    build_dependencies(here, sdk, run)
    # No completion stamp until every required stage has actually succeeded.
    (sdk / 'bootstrap-runtime.complete').write_text(f'LLVM 19.1.1 and {arch} runtime recipes completed\n')


if __name__ == '__main__':
    main()
