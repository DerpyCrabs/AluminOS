#!/usr/bin/env python3
"""Freeze the bytes used by a build; manifest paths are relative to the snapshot.

No Git metadata is required. Reject links and special files rather than allowing
build inputs to escape the snapshot. Exclusions are output/cache/VCS directories.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys

SKIP = {'.git', 'target', '__pycache__', '.venv', 'artifacts', '.cache'}

def excluded_directory(base, source, name):
    # Cargo's target/ ignore applies at every depth; cache roots only at root.
    return name == 'target' or (Path(base) == source and name in SKIP)


def snapshot(source, destination, manifest):
    source, destination = Path(source).resolve(), Path(destination).resolve()
    destination.mkdir()  # Never reuse or overwrite another invocation's source.
    records = {}
    for base, directories, files in os.walk(source, followlinks=False):
        directories[:] = sorted(d for d in directories if not excluded_directory(base, source, d))
        files = [f for f in files if not f.endswith('.pyc')]
        for name in directories + sorted(files):
            path = Path(base) / name
            relative = path.relative_to(source)
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode) or not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
                raise ValueError(f'non-regular source input: {relative}')
            copied = destination / relative
            if stat.S_ISDIR(mode):
                copied.mkdir()
            else:
                shutil.copyfile(path, copied)
                copied.chmod(stat.S_IMODE(mode) & ~0o222)
                records[relative.as_posix()] = hashlib.sha256(copied.read_bytes()).hexdigest()
    Path(manifest).write_text(json.dumps({'algorithm': 'sha256', 'excluded_root_directories': sorted(SKIP), 'excluded_directory_names': ['target'], 'excluded_file_suffixes': ['.pyc'],
                                        'files': records}, sort_keys=True, indent=2) + '\n')


def verify(source, manifest):
    source = Path(source).resolve()
    expected = json.loads(Path(manifest).read_text())['files']
    actual = {}
    for base, directories, files in os.walk(source, followlinks=False):
        directories[:] = sorted(d for d in directories if not excluded_directory(base, source, d))
        for name in directories + sorted(f for f in files if not f.endswith('.pyc')):
            path = Path(base) / name
            mode = path.lstat().st_mode
            if stat.S_ISLNK(mode) or not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
                raise ValueError(f'non-regular source input: {path}')
            if stat.S_ISREG(mode):
                actual[path.relative_to(source).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    if actual != expected:
        raise ValueError('source snapshot changed during build')


if __name__ == '__main__':
    if sys.argv[1] == '--verify':
        verify(*sys.argv[2:])
    else:
        snapshot(*sys.argv[1:])
