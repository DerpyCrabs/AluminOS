#!/usr/bin/env python3
"""Extend the native archive recipe without overwriting patched sources."""
import hashlib
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
if socket.gethostname().split('.')[0] not in ('spark-a862', 'spark-acb5', 'lunarempire'):
    raise SystemExit('Use an admitted build runner')
here = Path(__file__).resolve().parent
port = here.parents[1] / 'personality/libc'
work = Path(os.environ.get('CXX_WORK', str(Path(__file__).resolve().parents[2] / 'target/current-sdk')))
sys.path.insert(0,str(here/'current'))
from mlibc_bulk_read import remove_prepared, prepare_stream
remove_prepared(work)
subprocess.run([sys.executable, str(here / 'native-prepare.py')], check=True)
entries = []
for line in (here / 'runtime-artifacts.lock').read_text().splitlines():
    if not line or line.startswith('#'):
        continue
    digest, name, url = line.split()
    entries.append((digest, name, url, 'mlibc/subprojects/' + name.removesuffix('.tar.gz')))
for line in (here / 'artifacts.lock').read_text().splitlines():
    if ' source compiler-rt-' in line:
        digest, _, name, url = line.split()
        entries.append((digest, name, url, 'llvm/compiler-rt'))
for digest, name, url, tree in entries:
    archive = work / 'downloads' / name
    if not archive.exists():
        partial = archive.with_suffix(archive.suffix + '.partial')
        subprocess.run(['curl', '-fL', '--proto', '=https', '--proto-redir', '=https', '--max-time', '120',
                        '--max-filesize', '10000000', url, '-o', str(partial)], check=True)
        partial.rename(archive)
    if hashlib.file_digest(archive.open('rb'), 'sha256').hexdigest() != digest:
        raise SystemExit(f'Hash mismatch: {name}')
    dest = work / 'native-source' / tree
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=work / 'native-source') as tmp:
            with tarfile.open(archive) as tar:
                top = tar.getmembers()[0].name.split('/')[0]
                tar.extractall(tmp, filter='data')
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(Path(tmp) / top), dest)
    print(f'{name}: SHA256 verified', flush=True)
mlibc = work / 'native-source/mlibc'
for name in ('freestnd-c-hdrs', 'freestnd-cxx-hdrs'):
    shutil.copytree(mlibc / 'subprojects/packagefiles' / name, mlibc / 'subprojects' / name, dirs_exist_ok=True)
patch = port / 'patches/mlibc-runtime.patch'
cmd = ['patch', '--batch', '--fuzz=0', '-p1', '-i', str(patch)]
if subprocess.run(cmd + ['--dry-run', '--forward'], cwd=mlibc, capture_output=True).returncode == 0:
    subprocess.run(cmd + ['--forward'], cwd=mlibc, check=True)
elif subprocess.run(cmd + ['--dry-run', '--reverse'], cwd=mlibc, capture_output=True).returncode != 0:
    raise SystemExit('Unexpected mlibc runtime patch state; refusing to overwrite')
shutil.copytree(port / 'include', mlibc / 'sysdeps/aluminos/include', dirs_exist_ok=True)
for arch in ('aarch64', 'x86_64'):
    shutil.copytree(port / 'include', work / 'sysroots' / arch / 'usr/include', dirs_exist_ok=True)
print('Runtime port ready; no runtime definitions or Linux loader installed.')
# Apply before Meson builds libc: file-io.hpp changes the abstract_file vtable,
# so the normal dependency graph must rebuild every consumer.
prepare_stream(work)
