#!/usr/bin/env python3
"""Build the first OS-independent Mesa Rust compiler modules for native x86_64.

Run upstream behavior tests on the build host; cross-compile the same adapted
sources against core/alloc only. This is not a NAK/NVK build or a GPU test.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import urllib.request
from prepare import archive_root

MODULES = {
    **{name: f'src/compiler/rust/{name}.rs' for name in (
        'as_slice', 'bitset', 'depth_first_search', 'lower_bounded', 'smallvec', 'vec_pair',
        'cfg', 'dataflow', 'enum_as_u8')},
    'union_find': 'src/compiler/rust/union_find.rs',
    'bitview': 'src/util/rust/bitview.rs',
}
CORE = ('array', 'cmp', 'fmt', 'hash', 'iter', 'marker', 'mem', 'num', 'ops', 'ptr', 'slice')


def adapt(source):
    if 'SPDX-License-Identifier: MIT' not in source:
        raise ValueError('expected MIT compiler source')
    # Preserve host-only upstream test imports (RandomState and HashSet).
    # Production is still checked independently for any remaining std service.
    source, marker, tests = source.partition('#[cfg(test)]\nmod tests')
    source = source.replace('std::collections::HashMap', 'hashbrown::HashMap')
    source = source.replace('std::collections::{hash_map, HashMap}', 'hashbrown::{hash_map, HashMap}')
    source = source.replace('std::collections::VecDeque', 'alloc::collections::VecDeque')
    source = re.sub(r'\bstd::(' + '|'.join(CORE) + r')\b', r'core::\1', source)
    source = source.replace('std::vec::', 'alloc::vec::')
    if 'std::' in source:
        raise ValueError('unhandled runtime dependency; adapt explicitly')
    lines = source.splitlines(keepends=True)
    index = max((i + 1 for i, line in enumerate(lines) if line.startswith('//!')), default=0)
    lines.insert(index, '#[allow(unused_imports)]\nuse alloc::{boxed::Box, vec::Vec};\n')
    if marker:
        tests = tests.replace('{', '{\n    #[allow(unused_imports)]\n    use std::{prelude::rust_2021::*, eprintln, panic};', 1)
    return ''.join(lines) + marker + tests


def cached_archive(work, name, pin):
    suffix = '.tar.gz' if pin['url'].endswith('.tar.gz') else ('.tar.xz' if name == 'mesa' else '.crate')
    archive = work / (name + '-' + pin.get('revision', pin['version']) + suffix)
    if not archive.exists():
        temporary = archive.with_suffix('.download')
        print(f'Fetching pinned source: {pin["url"]}', flush=True)
        with urllib.request.urlopen(pin['url'], timeout=60) as response, temporary.open('wb') as output:
            while chunk := response.read(1024 * 1024):
                output.write(chunk)
        if hashlib.sha256(temporary.read_bytes()).hexdigest() != pin['sha256']:
            raise ValueError('download SHA256 mismatch')
        temporary.rename(archive)
    return archive


def run(work):
    subprocess.run([sys.executable, '-B', '-m', 'unittest', 'discover', '-s',
                    str(Path(__file__).parent)], check=True)
    pins = json.loads(Path(__file__).with_name('sources.json').read_text())
    pin = pins['mesa']
    work.mkdir(parents=True, exist_ok=True)
    archive = cached_archive(work, 'mesa', pin)
    hash_archive = cached_archive(work, 'hashbrown', pins['hashbrown'])
    with hash_archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pins['hashbrown']['sha256']:
            raise ValueError('hashbrown source SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar:
            tar.extractall(work, filter='data')
    hash_source = work / ('hashbrown-' + pins['hashbrown']['version'])
    for notice in ('LICENSE-MIT', 'LICENSE-APACHE'):
        if not (hash_source / notice).is_file():
            raise ValueError('hashbrown license missing')
    out = work / 'rust-core'
    out.mkdir(exist_ok=True)
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('cached source SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar:
            prefix = archive_root(pin) + '/'
            manifest = {}
            for name, relative in MODULES.items():
                raw = tar.extractfile(prefix + relative).read()
                manifest[relative] = hashlib.sha256(raw).hexdigest()
                (out / (name + '.rs')).write_text(adapt(raw.decode()))
            (out / 'UPSTREAM-LICENSE.rst').write_bytes(tar.extractfile(prefix + 'docs/license.rst').read())
    (out / 'source-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (out / 'bitview_tests.rs').write_bytes(Path(__file__).with_name('bitview_tests.rs').read_bytes())
    (out / 'lib.rs').write_text('#![no_std]\n#[macro_use]\nextern crate alloc;\n#[cfg(test)] extern crate std;\n'
        + '\n'.join(f'pub mod {name};' for name in MODULES) + '\n#[cfg(test)] mod bitview_tests;\n')
    common = ['rustc', '--edition=2021', '--crate-name', 'mesa_compiler_core', str(out / 'lib.rs')]
    for target in ('host', 'x86_64-unknown-none'):
        artifacts = out / target
        artifacts.mkdir(exist_ok=True)
        target_args = [] if target == 'host' else ['--target=' + target, '-Cpanic=abort']
        dependency = artifacts / 'libhashbrown.rlib'
        # No default-hasher, allocator-api2, equivalent, or OS dependencies.
        # Upstream algorithms supply their existing BuildHasher parameter.
        subprocess.run(['rustc', '--edition=2021', '--crate-name=hashbrown', '--crate-type=rlib',
                        str(hash_source / 'src/lib.rs'), *target_args, '-O', '-o', str(dependency)], check=True)
        extern = ['--extern', 'hashbrown=' + str(dependency)]
        if target == 'host':
            subprocess.run([*common, *extern, '--test', '-o', str(artifacts / 'upstream-tests')], check=True)
            subprocess.run([str(artifacts / 'upstream-tests')], check=True)
        else:
            subprocess.run([*common, *extern, '--crate-type=rlib', *target_args,
                            '-O', '-o', str(artifacts / 'libmesa_compiler_core.rlib')], check=True)
    print('Mesa compiler core: upstream tests passed; x86_64 core/alloc-only rlib built.', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    run(parser.parse_args().work.resolve())
