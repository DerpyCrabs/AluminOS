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

MODULES = {
    **{name: f'src/compiler/rust/{name}.rs' for name in (
        'as_slice', 'bitset', 'depth_first_search', 'lower_bounded', 'smallvec', 'vec_pair')},
    'bitview': 'src/nouveau/rust/bitview/lib.rs',
}
CORE = ('cmp', 'fmt', 'hash', 'iter', 'marker', 'mem', 'num', 'ops', 'ptr', 'slice')


def adapt(source):
    if 'SPDX-License-Identifier: MIT' not in source:
        raise ValueError('expected MIT compiler source')
    source = re.sub(r'\bstd::(' + '|'.join(CORE) + r')\b', r'core::\1', source)
    source = source.replace('std::vec::', 'alloc::vec::')
    if 'std::' in source:
        raise ValueError('unhandled runtime dependency; adapt explicitly')
    lines = source.splitlines(keepends=True)
    index = max((i + 1 for i, line in enumerate(lines) if line.startswith('//!')), default=0)
    lines.insert(index, '#[allow(unused_imports)]\nuse alloc::{boxed::Box, vec::Vec};\n')
    return ''.join(lines)


def run(work):
    subprocess.run([sys.executable, '-B', '-m', 'unittest', 'discover', '-s',
                    str(Path(__file__).parent)], check=True)
    pin = json.loads(Path(__file__).with_name('sources.json').read_text())['mesa']
    work.mkdir(parents=True, exist_ok=True)
    archive = work / ('mesa-' + pin['version'] + '.tar.xz')
    if not archive.exists():
        temporary = archive.with_suffix('.download')
        print(f'Fetching pinned source: {pin["url"]}', flush=True)
        with urllib.request.urlopen(pin['url'], timeout=60) as response, temporary.open('wb') as output:
            while chunk := response.read(1024 * 1024):
                output.write(chunk)
        if hashlib.sha256(temporary.read_bytes()).hexdigest() != pin['sha256']:
            raise ValueError('download SHA256 mismatch')
        temporary.rename(archive)
    out = work / 'rust-core'
    out.mkdir(exist_ok=True)
    with archive.open('rb') as stream:
        if hashlib.file_digest(stream, 'sha256').hexdigest() != pin['sha256']:
            raise ValueError('cached source SHA256 mismatch')
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode='r:*') as tar:
            prefix = 'mesa-' + pin['version'] + '/'
            manifest = {}
            for name, relative in MODULES.items():
                raw = tar.extractfile(prefix + relative).read()
                manifest[relative] = hashlib.sha256(raw).hexdigest()
                (out / (name + '.rs')).write_text(adapt(raw.decode()))
            (out / 'UPSTREAM-LICENSE.rst').write_bytes(tar.extractfile(prefix + 'docs/license.rst').read())
    (out / 'source-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (out / 'bitview_tests.rs').write_bytes(Path(__file__).with_name('bitview_tests.rs').read_bytes())
    (out / 'lib.rs').write_text('#![no_std]\n#[macro_use]\nextern crate alloc;\n'
        + '\n'.join(f'pub mod {name};' for name in MODULES) + '\n#[cfg(test)] mod bitview_tests;\n')
    common = ['rustc', '--edition=2021', '--crate-name', 'mesa_compiler_core', str(out / 'lib.rs')]
    subprocess.run([*common, '--test', '-o', str(out / 'upstream-tests')], check=True)
    subprocess.run([str(out / 'upstream-tests')], check=True)
    subprocess.run([*common, '--crate-type=rlib', '--target=x86_64-unknown-none',
                    '-Cpanic=abort', '-O', '-o', str(out / 'libmesa_compiler_core.rlib')], check=True)
    print('Mesa compiler core: upstream tests passed; x86_64 core/alloc-only rlib built.', flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work', type=Path, required=True)
    run(parser.parse_args().work.resolve())
