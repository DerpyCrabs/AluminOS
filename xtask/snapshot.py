#!/usr/bin/env python3
"""Record and verify source identity without copying the working tree.

No Git metadata is required. Reject links and special files rather than allowing
build inputs to escape the checkout. Exclusions are output/cache/VCS directories.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import tempfile

SKIP = {'.git', 'target', '__pycache__', '.venv', 'artifacts', '.cache'}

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
        raise SystemExit("snapshot.py --record SOURCE MANIFEST | --verify SOURCE MANIFEST")
