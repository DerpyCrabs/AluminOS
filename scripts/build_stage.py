"""Reuse completed build stages while their source and owned outputs are unchanged.

Source contents identify recipes. Output metadata uses the same local-file trust
model as Ninja/Cargo; downstream package admission still verifies archive hashes.
No failed or concurrently modified stage publishes a reuse receipt.
"""
import hashlib
import json
import os
from pathlib import Path

_filesystem_ids = {}


def file_identity(path):
    """Local build cache identity, including replacement and restored-mtime edits."""
    stat = path.stat()
    # Btrfs assigns anonymous st_dev numbers again at mount time. Those numbers
    # invalidate the entire SDK after reboot despite unchanged files. statfs's
    # filesystem identity survives remounts and still separates filesystems.
    if stat.st_dev not in _filesystem_ids:
        _filesystem_ids[stat.st_dev] = os.statvfs(path).f_fsid
    return ['fsid:'+str(_filesystem_ids[stat.st_dev]), stat.st_ino, stat.st_size, stat.st_mtime_ns,
            stat.st_ctime_ns, stat.st_mode]


def content_digest(path, cache):
    identity = file_identity(path)
    key = ':'.join(map(str, identity))
    if key not in cache:
        with path.open('rb') as stream:
            digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        if file_identity(path) != identity:
            raise RuntimeError('build input changed while hashing: '+str(path))
        cache[key] = digest
    return cache[key]


def files(paths, excluded=()):
    for path in map(Path, paths):
        if not path.exists():
            yield path
        elif path.is_dir():
            for directory, directories, names in os.walk(path):
                directories[:] = sorted(name for name in directories
                                        if name not in (*excluded,'__pycache__'))
                for name in sorted(names):
                    child=Path(directory)/name
                    if child.is_file() and child.suffix != '.pyc':yield child
        else:
            yield path


def sources(paths, cache=None, ignored=()):
    # Keep content hashes across invocations, with the same metadata identity
    # used for owned outputs. Retain only this scan's identities in the receipt.
    previous = dict(cache) if cache is not None else {}
    observed = {}
    result = {}
    ignored = set(map(Path, ignored))
    for path in files(paths,excluded=('target','node_modules','.git')):
        if path in ignored: continue
        if not path.is_file():
            result[str(path)] = None
            continue
        identity = file_identity(path)
        digest = content_digest(path, previous)
        if file_identity(path) != identity:
            raise RuntimeError('build source changed while scanning: '+str(path))
        observed[':'.join(map(str, identity))] = digest
        result[str(path)] = digest
    if cache is not None:
        cache.clear()
        cache.update(observed)
    return result


def outputs(paths):
    result = {}
    for root in map(Path, paths):
        if not root.exists():
            return None
        for path in files([root]):
            result[str(path)] = file_identity(path)
    return result or None


def stage(receipt, inputs, produce, artifacts, dependency=None, ignored_sources=()):
    receipt = Path(receipt)
    old = json.loads(receipt.read_text()) if receipt.is_file() else {}
    source_cache = dict(old.get('source_cache', {}))
    identity = dict(sources=sources(inputs, source_cache, ignored_sources), dependency=dependency)
    if old.get('identity') == identity:
        current = outputs(artifacts(old.get('value')))
        if current is not None and current == old.get('outputs'):
            if old.get('source_cache') != source_cache:
                old['source_cache'] = source_cache
                pending = receipt.with_suffix('.pending')
                pending.write_text(json.dumps(old))
                pending.replace(receipt)
            print('Reuse build stage: '+receipt.stem, flush=True)
            return old['value']
    # Invalidate before execution, including failures after an earlier success.
    receipt.unlink(missing_ok=True)
    value = produce()
    observed = outputs(artifacts(value))
    if observed is None or sources(inputs, source_cache, ignored_sources) != identity['sources']:
        raise RuntimeError('build stage outputs missing or sources changed: '+receipt.stem)
    receipt.parent.mkdir(parents=True, exist_ok=True)
    pending = receipt.with_suffix('.pending')
    pending.write_text(json.dumps(dict(identity=identity, value=value, outputs=observed,
                                      source_cache=source_cache)))
    pending.replace(receipt)
    return value
