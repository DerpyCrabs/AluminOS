# SPDX-License-Identifier: MIT
"""Create a new disposable browser root from authenticated resources, without mounts."""
import argparse
import hashlib
import io
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
import tempfile
from namespace_oracle import prepare as prepare_journal

LIMIT = 8 * 1024 * 1024
FEATURES = 'none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize'


def resources(bundle, digest):
    with bundle.open('rb') as source:
        data = source.read(LIMIT + 1)
    if len(data) > LIMIT or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError('resource size or digest mismatch')
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:') as archive:
        for entry in archive:
            name = entry.name
            path = PurePosixPath(name)
            # These names also pass through debugfs's command language. Reject
            # quoting/control syntax rather than trying to escape it there.
            if (not entry.isfile() or not re.fullmatch(r'[A-Za-z0-9_.+/-]+', name)
                    or path.is_absolute() or str(path) != name
                    or any(part in ('.', '..') for part in name.split('/'))
                    or len(name.encode()) > 4095 or any(len(p.encode()) > 255 for p in path.parts)
                    or path.parts[0] in ('home', 'tmp', 'lost+found') or name in files
                    or entry.size < 0 or entry.size > LIMIT or len(files) >= 4096):
                raise ValueError('unsupported resource entry: '+name)
            files[name] = archive.extractfile(entry).read()
    if not files or sum(map(len, files.values())) > LIMIT:
        raise ValueError('resource payload bound')
    for name in files:
        if any(str(parent) in files for parent in PurePosixPath(name).parents):
            raise ValueError('resource file/directory collision')
    return files


def run(argv):
    result = subprocess.run(argv, capture_output=True)
    if result.returncode:
        raise ValueError('command failed: '+str(argv)+'\n'+(result.stdout+result.stderr).decode(errors='replace'))
    return result.stdout


def debug(image, command):
    return run(['debugfs', '-R', command, str(image)])


def verify(image, files):
    run(['e2fsck', '-fn', str(image)])
    for name, payload in files.items():
        if debug(image, 'cat /'+name) != payload:
            raise ValueError('resource content mismatch: '+name)
    identities = {'/': (0, 0, '0755'), '/home': (0, 0, '0755'),
                  '/home/browser': (1000, 1000, '0700'), '/tmp': (0, 0, '01777')}
    for name in files:
        identities['/'+name] = (0, 0, '0444')
        for parent in PurePosixPath(name).parents:
            if str(parent) != '.': identities['/'+str(parent)] = (0, 0, '0555')
    for name, (uid, gid, mode) in identities.items():
        stat = debug(image, 'stat '+name).decode()
        kind = 'regular' if name[1:] in files else 'directory'
        if (not re.search(r'User:\s+'+str(uid)+r'\s+Group:\s+'+str(gid)+r'\b', stat)
                or not re.search(r'Mode:\s+0*'+mode.lstrip('0')+r'\b', stat)
                or 'Type: '+kind not in stat):
            raise ValueError('root volume identity/mode mismatch: '+name)


def create(bundle, digest, output):
    files = resources(bundle, digest)  # Validate before creating output.
    # Never format an existing path (including symlinks or block devices).
    with os.fdopen(os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600), 'wb') as image:
        image.truncate(128 * 1024 * 1024)
        image.flush()
        os.fsync(image.fileno())
    with tempfile.TemporaryDirectory(prefix='browser-root-', dir=output.parent) as temporary:
        root = Path(temporary)/'root'
        root.mkdir()
        for name, payload in files.items():
            path = root/name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(payload)
        (root/'home/browser').mkdir(parents=True)
        (root/'tmp').mkdir()
        run(['mke2fs', '-t', 'ext4', '-F', '-b4096', '-I256', '-O', FEATURES,
             '-E', 'lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0', '-d', str(root), str(output)])
        commands = []
        for path in sorted(root.rglob('*')):
            name = '/'+path.relative_to(root).as_posix()
            uid = 1000 if name == '/home/browser' else 0
            mode = '0100444' if path.is_file() else '040555'
            if name == '/home': mode = '040755'
            if name == '/home/browser': mode = '040700'
            if name == '/tmp': mode = '041777'
            commands.extend(f'set_inode_field {name} {field} {value}' for field, value in [('uid', uid), ('gid', uid), ('mode', mode)])
        commands.append('set_inode_field / mode 040755')
        script = Path(temporary)/'metadata.txt'
        script.write_text('\n'.join(commands)+'\n')
        run(['debugfs', '-w', '-f', str(script), str(output)])
    prepare_journal(output)
    verify(output, files)
    with output.open('rb') as image: os.fsync(image.fileno())
    return files


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('bundle', type=Path)
    parser.add_argument('digest')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    create(args.bundle, args.digest, args.output)
