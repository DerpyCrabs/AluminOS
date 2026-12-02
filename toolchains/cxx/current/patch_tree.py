"""Apply overlapping patches to pristine archive files, publishing only changes."""
from pathlib import Path, PurePosixPath
import json
import os
import shutil
import stat
import time
import subprocess
import tarfile
import tempfile


def previous_stat(path):
    try:
        return path.lstat() if path is not None else None
    except FileNotFoundError:
        return None


def identical_file(source, destination, current, previous):
    if previous is None or current.st_mode != previous.st_mode or current.st_size != previous.st_size:
        return False
    with source.open('rb') as left, destination.open('rb') as right:
        while True:
            chunk = left.read(256 * 1024)
            if chunk != right.read(256 * 1024):
                return False
            if not chunk:
                return True


def fresh_mtime(previous):
    now = time.time_ns()
    return max(now, previous.st_mtime_ns + 1_000_000_000) if previous else now


def publish_file(source, destination):
    source, destination = Path(source), Path(destination)
    previous = previous_stat(destination)
    if identical_file(source, destination, source.stat(), previous):
        return
    if previous and stat.S_ISLNK(previous.st_mode):
        destination.unlink()
    shutil.copyfile(source, destination)
    shutil.copymode(source, destination)
    os.utime(destination, ns=(source.stat().st_atime_ns, fresh_mtime(previous)))


def apply_patches(archive, tree, patches):
    paths = set()
    for patch in patches:
        for line in patch.read_text().splitlines():
            if not line.startswith(('+++ b/', '--- a/')):
                continue
            name = line[6:].split('\t')[0]
            relative = PurePosixPath(name)
            if relative.is_absolute() or '..' in relative.parts:
                raise ValueError('Invalid patch path')
            paths.add(name)
    marker = tree / '.aluminos-patch-paths.json'
    previous = set(json.loads(marker.read_text())) if marker.exists() else set()
    for name in previous:
        relative = PurePosixPath(name)
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('Invalid previous patch path')
    restore = paths | previous
    removed = set()
    with tempfile.TemporaryDirectory(dir=tree.parent) as directory:
        staging = Path(directory)
        with tarfile.open(archive) as source:
            prefix = source.getmembers()[0].name.split('/')[0] + '/'
            for name in sorted(restore):
                try:
                    member = source.getmember(prefix + name)
                except KeyError:
                    if name not in paths:
                        removed.add(name) # A removed patch used to create this file.
                    continue  # A current patch may create a new file.
                if not member.isfile():
                    raise ValueError('Patch input is not a regular file')
                destination = staging / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(source.extractfile(member).read())
                destination.chmod(tarfile.data_filter(member, staging).mode)
        for patch in patches:
            result = subprocess.run(['patch', '--batch', '--force', '--fuzz=0', '-p1',
                '-i', str(patch.resolve()), '--forward'], cwd=staging,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if result.returncode:
                print(result.stdout.decode(errors='replace'), end='')
                result.check_returncode()
        # No partial source updates when a patch fails.
        for name in sorted(restore - removed):
            source = staging / name
            destination = tree / name
            if not source.exists():
                removed.add(name)
                continue
            destination.parent.mkdir(parents=True, exist_ok=True)
            publish_file(source, destination)
        for name in removed:
            (tree / name).unlink(missing_ok=True)
        manifest = json.dumps(sorted(paths)) + '\n'
        if not marker.exists() or marker.read_text() != manifest:
            marker.write_text(manifest)
