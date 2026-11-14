#!/usr/bin/env python3
"""Prepare separate port trees from checked archives; never bootstrap over edits."""
import hashlib
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tarfile
import tempfile

if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5', 'lunarempire'):
    raise SystemExit('Use an admitted build runner')
here = Path(__file__).resolve().parent
port = here.parents[1] / 'personality/libc'
work = Path(os.environ.get('CXX_WORK', str(Path(__file__).resolve().parents[2] / 'target/current-sdk')))
if not work.is_absolute() or any(c.isspace() for c in str(work)):
    raise SystemExit('CXX_WORK must be an absolute path without whitespace')
inputs = {}
for lock in ('artifacts.lock', 'native-artifacts.lock'):
    for line in (here / lock).read_text().splitlines():
        if not line or line.startswith('#'):
            continue
        digest, kind, name, url = line.split()
        if kind == 'source':
            inputs[name] = (digest, url)
# compiler-rt is not needed to compile these archives; its unresolved helpers
# remain in the symbol inventory. Do not build unrelated runtime components.
trees = {
    'mlibc': 'mlibc.tar.gz',
    'simdutf': 'simdutf.tar.gz', 'fastfloat': 'fastfloat.tar.gz',
    'llvm/cmake': 'cmake-19.1.1.src.tar.xz',
    'llvm/runtimes': 'runtimes-19.1.1.src.tar.xz',
    'llvm/libcxx': 'libcxx-19.1.1.src.tar.xz',
    'llvm/libcxxabi': 'libcxxabi-19.1.1.src.tar.xz',
    'llvm/llvm': 'llvm-19.1.1.src.tar.xz',
}
(work / 'downloads').mkdir(parents=True, exist_ok=True)
(work / 'native-source').mkdir(exist_ok=True)
for name, archive in trees.items():
    digest, url = inputs[archive]
    path = work / 'downloads' / archive
    if not path.exists():
        partial = path.with_suffix(path.suffix + '.partial')
        subprocess.run(['curl', '-fL', '--proto', '=https', '--proto-redir', '=https',
                        '--max-time', '180', '--max-filesize', '100000000', url,
                        '-o', str(partial)], check=True)
        partial.rename(path)
    if hashlib.file_digest(path.open('rb'), 'sha256').hexdigest() != digest:
        raise SystemExit(f'Hash mismatch: {path}')
    dest = work / 'native-source' / name
    if dest.is_symlink():
        raise SystemExit(f'Refusing symlink source tree: {dest}')
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=work / 'native-source') as tmp:
            with tarfile.open(path) as tar:
                members = tar.getmembers()
                top = members[0].name.split('/')[0]
                if name == 'llvm/llvm':
                    # Only LLVM CMake modules, not the 500+ MB LLVM source tree.
                    members = [m for m in members if m.name.startswith(top + '/cmake/')]
                tar.extractall(tmp, members=members, filter='data')
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(Path(tmp) / top), dest)
    print(f'{archive}: SHA256 verified; tree {dest}', flush=True)
for name, filename in [('mlibc','mlibc.patch'), ('simdutf','simdutf.patch'),
                       ('llvm/libcxx','libcxx-aluminos-locale.patch')]:
    patch = port / 'patches' / filename
    cmd = ['patch', '--batch', '--fuzz=0', '-p1', '-i', str(patch)]
    cwd = work / 'native-source' / name
    if subprocess.run(cmd + ['--dry-run', '--forward'], cwd=cwd, capture_output=True).returncode == 0:
        subprocess.run(cmd + ['--forward'], cwd=cwd, check=True)
    elif subprocess.run(cmd + ['--dry-run', '--reverse'], cwd=cwd, capture_output=True).returncode == 0:
        print(f'{name}: exact patch already applied', flush=True)
    else:
        raise SystemExit(f'{name}: source differs from pinned patch; refusing to overwrite')
shutil.copytree(port / 'sysdeps/aluminos', work / 'native-source/mlibc/sysdeps/aluminos', dirs_exist_ok=True)
print('Prepared. Run native.sh headers/runtimes/deps for each architecture.')
