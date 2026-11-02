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
import tempfile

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


def identity(info):
    return [info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns, info.st_mode]


def digest_file(path, before):
    with path.open('rb') as stream:
        if identity(os.fstat(stream.fileno())) != identity(before):
            raise ValueError(f'source changed before hashing: {path}')
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        if identity(os.fstat(stream.fileno())) != identity(before):
            raise ValueError(f'source changed while hashing: {path}')
    if identity(path.lstat()) != identity(before):
        raise ValueError(f'source replaced while hashing: {path}')
    return digest


def records(source):
    source = Path(source).resolve()
    cache_path = source / 'target/xtask/source-digests.json'
    try:
        payload = json.loads(cache_path.read_text())
        cached = payload
        cached = cached['files'] if cached.get('version') == 1 and cached.get('source') == str(source) else {}
        if not isinstance(cached, dict): cached = {}
        checksum = payload.get('files_sha256')
        if hashlib.sha256(json.dumps(cached, sort_keys=True, separators=(',', ':')).encode()).hexdigest() != checksum:
            cached = {}
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        cached = {}
    actual, updated = {}, {}
    stats = {'hashed_files': 0, 'hashed_bytes': 0, 'reused_files': 0}

    def walk(directory, prefix='', at_root=False):
        with os.scandir(directory) as entries:
            for entry in entries:
                relative = prefix + entry.name
                if entry.is_dir(follow_symlinks=False):
                    if entry.name == 'target' or (at_root and entry.name in SKIP): continue
                    walk(entry.path, relative + '/')
                    continue
                if entry.name.endswith('.pyc'): continue
                info = entry.stat(follow_symlinks=False)
                if not stat.S_ISREG(info.st_mode):
                    raise ValueError(f'non-regular source input: {entry.path}')
                stamp = identity(info)
                old = cached.get(relative)
                if (isinstance(old, list) and len(old) == 2 and old[0] == stamp
                        and isinstance(old[1], str) and len(old[1]) == 64):
                    digest = old[1]
                    stats['reused_files'] += 1
                else:
                    digest = digest_file(Path(entry.path), info)
                    stats['hashed_files'] += 1
                    stats['hashed_bytes'] += info.st_size
                actual[relative] = digest
                updated[relative] = [stamp, digest]
    walk(source, at_root=True)
    if updated == cached:
        print('Source digests: ' + json.dumps(stats, sort_keys=True))
        return actual
    cache_path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode='w', dir=cache_path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump({'version': 1, 'source': str(source), 'files': updated,
                   'files_sha256': hashlib.sha256(json.dumps(updated, sort_keys=True, separators=(',', ':')).encode()).hexdigest()},
                  stream, separators=(',', ':'))
    try:
        temporary.replace(cache_path)
    finally:
        temporary.unlink(missing_ok=True)
    print('Source digests: ' + json.dumps(stats, sort_keys=True))
    return actual


def record(source, manifest):
    """Reuse hashes only while file identity, size, mtime and ctime match."""
    Path(manifest).write_text(json.dumps({'algorithm': 'sha256', 'source': str(Path(source).resolve()),
                                        'digest_reuse': 'device-inode-size-mtime_ns-ctime_ns-mode',
                                        'files': records(source)}, sort_keys=True, indent=2) + '\n')


def verify(source, manifest):
    actual = records(source)
    expected = json.loads(Path(manifest).read_text())['files']
    if actual != expected:
        added = sorted(actual.keys() - expected.keys())
        removed = sorted(expected.keys() - actual.keys())
        changed = sorted(name for name in actual.keys() & expected.keys() if actual[name] != expected[name])
        raise ValueError(f'source changed during build: added={added}, removed={removed}, changed={changed}')


if __name__ == '__main__':
    if sys.argv[1] == '--record':
        record(*sys.argv[2:])
    elif sys.argv[1] == '--verify':
        verify(*sys.argv[2:])
    else:
        snapshot(*sys.argv[1:])
