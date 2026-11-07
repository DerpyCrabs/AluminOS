# SPDX-License-Identifier: MIT
"""Disposable C-workload image preparation and independent e2fsprogs oracle."""
from pathlib import Path
import struct
import subprocess
import sys
import os
import tempfile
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


def verify(before, after, git=False):
    fsck(after)
    for name in ['/extent-probe', '/lost+found/nested', '/orphan-a', '/orphan-b']:
        if debugfs(before, 'cat '+name) != debugfs(after, 'cat '+name):
            raise ValueError('C workload modified unrelated file '+name)
    for name in ['/', '/lost+found', *([] if git else ['/native'])]:
        if debugfs(before, 'ls -p '+name) != debugfs(after, 'ls -p '+name):
            raise ValueError('C workload left namespace changes at '+name)
    with before.open('rb') as a, after.open('rb') as b:
        a.seek(1024); b.seek(1024); old, new = a.read(1024), b.read(1024)
    if not git and old[12:20] != new[12:20]:
        raise ValueError('C workload leaked blocks or inodes')
    if struct.unpack_from('<I', new, 96)[0] & 4 or struct.unpack_from('<I', new, 232)[0]:
        raise ValueError('C workload left recovery or orphan state')
    if git:
        if debugfs(after, 'cat /native/repository/HEAD') != b'ref: refs/heads/main\n':
            raise ValueError('Git did not initialize the expected branch')
        entries = {line.split('/')[5] for line in debugfs(after, 'ls -p /native').decode().splitlines() if line.startswith('/')}
        if entries != {'.', '..', 'repository'}:
            raise ValueError('unexpected Git workload namespace')
        extracted = Path(tempfile.mkdtemp(prefix='git-oracle-', dir=after.parent))
        debugfs(after, 'rdump /native/repository '+str(extracted))
        repo = extracted/'repository'
        env = {key:value for key,value in os.environ.items() if not key.startswith('GIT_')}
        env.update(HOME=str(extracted), GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null', GIT_CONFIG_SYSTEM='/dev/null')
        result = subprocess.run(['git', '--git-dir='+str(repo), '-c', 'core.fsmonitor=false', '-c', 'core.hooksPath=/dev/null', 'fsck', '--strict'], env=env, capture_output=True)
        (extracted/'fsck.log').write_bytes(result.stdout+result.stderr)
        if result.returncode: raise ValueError('host Git rejected initialized repository')
        bare = subprocess.check_output(['git', 'config', '--no-includes', '--file', str(repo/'config'), '--get', 'core.bare'], env=env)
        if bare != b'true\n': raise ValueError('Git repository is not bare')
        print('Independent host Git fsck and bare repository metadata verified')
    else:
        print('C workload namespace and allocation counts verified')
    print('Unrelated content and clean mount verified')


if __name__ == '__main__':
    if sys.argv[1] == '--prepare': prepare(Path(sys.argv[2]))
    else: verify(Path(sys.argv[1]), Path(sys.argv[2]), git=sys.argv[3:]==["--git"])
