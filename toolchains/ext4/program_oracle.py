# SPDX-License-Identifier: MIT
"""Disposable C-workload image preparation and independent e2fsprogs oracle."""
from pathlib import Path
import struct
import subprocess
import sys
from namespace_oracle import prepare as prepare_journal


def debugfs(image, query, write=False):
    result = subprocess.run(['debugfs', *(['-w'] if write else []), '-R', query, str(image)], capture_output=True, check=True)
    return result.stdout


def fsck(image):
    result = subprocess.run(['e2fsck', '-fn', str(image)], capture_output=True)
    sys.stdout.buffer.write(result.stdout + result.stderr)
    if result.returncode != 0:
        raise ValueError('C program image failed e2fsck')


def prepare(image):
    prepare_journal(image)
    for query in ['mkdir /native', 'set_inode_field /native uid 1000', 'set_inode_field /native gid 1000', 'set_inode_field /native mode 040700']:
        debugfs(image, query, True)
    stat = debugfs(image, 'stat /native').decode()
    if 'User:  1000' not in stat or 'Type: directory' not in stat:
        raise ValueError('C program root identity')
    fsck(image)


def verify(before, after):
    fsck(after)
    for name in ['/extent-probe', '/lost+found/nested', '/orphan-a', '/orphan-b']:
        if debugfs(before, 'cat '+name) != debugfs(after, 'cat '+name):
            raise ValueError('C workload modified unrelated file '+name)
    for name in ['/', '/lost+found', '/native']:
        if debugfs(before, 'ls -p '+name) != debugfs(after, 'ls -p '+name):
            raise ValueError('C workload left namespace changes at '+name)
    with before.open('rb') as a, after.open('rb') as b:
        a.seek(1024); b.seek(1024); old, new = a.read(1024), b.read(1024)
    if old[12:20] != new[12:20]:
        raise ValueError('C workload leaked blocks or inodes')
    if struct.unpack_from('<I', new, 96)[0] & 4 or struct.unpack_from('<I', new, 232)[0]:
        raise ValueError('C workload left recovery or orphan state')
    print('C workload namespace, unrelated content, allocation counts and clean mount verified')


if __name__ == '__main__':
    if sys.argv[1] == '--prepare': prepare(Path(sys.argv[2]))
    else: verify(Path(sys.argv[1]), Path(sys.argv[2]))
