# SPDX-License-Identifier: MIT
"""Disposable C-workload image preparation and independent e2fsprogs oracle."""
from pathlib import Path
import struct
import subprocess
import sys
import os
import tempfile
import hashlib
import sqlite3
from namespace_oracle import prepare as prepare_journal


WORKLOAD_ROOT = '/native'


def debugfs(image, query, write=False):
    query = query.replace(' /native', ' '+WORKLOAD_ROOT)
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


def git_payload():
    return b''.join(hashlib.sha256(str(i).encode()).digest() for i in range(2176))


def git_object():
    payload=git_payload()
    return hashlib.sha1(b'blob '+str(len(payload)).encode()+b'\0'+payload).hexdigest()


def git_tree_data():
    return b'100644 tracked.bin\0'+bytes.fromhex(git_object())


def git_tree():
    tree=git_tree_data()
    return hashlib.sha1(b'tree '+str(len(tree)).encode()+b'\0'+tree).hexdigest()


def git_command(step):
    commands=[['/bin/git','init','--bare','--template=','--initial-branch=main','/native/repository'],
              ['/bin/git','--git-dir=/native/repository','hash-object','-w','/native/git-payload'],
              ['/bin/git','--git-dir=/native/repository','cat-file','blob',git_object()],
              ['/bin/git','--git-dir=/native/repository','update-index','--add','--cacheinfo','100644,'+git_object()+',tracked.bin'],
              ['/bin/git','--git-dir=/native/repository','write-tree'],
              ['/bin/git','--git-dir=/native/repository','--work-tree=/native','checkout-index','--all','--prefix=/native/checkout/'],
              ['/bin/git','--git-dir=/native/repository','--work-tree=/native/checkout','status','--porcelain=v1','--untracked-files=all']]
    if step not in range(len(commands)):raise ValueError('invalid Git step')
    return b'\0'.join(a.replace('/native', WORKLOAD_ROOT).encode() for a in commands[step])+b'\0'


def prepare_git_command(image,step):
    # Only harness control data changes between boots. Repository objects and
    # metadata are carried unchanged from the previous native guest.
    command=git_command(step)
    for name,data in [('git-command',command),*([('git-payload',git_payload())] if step==0 else [])]:
        source=image.parent/(name+'.bin');source.write_bytes(data)
        if step:debugfs(image,'rm /native/'+name,True)
        debugfs(image,'write '+str(source)+' /native/'+name,True)
        if debugfs(image,'cat /native/'+name)!=data:raise ValueError('Git fixture write failed')
    fsck(image)


def verify(before, after, git=False, step=None, sqlite_step=None, profile_step=None):
    fsck(after)
    if WORKLOAD_ROOT == '/native':
        for name in ['/extent-probe', '/lost+found/nested', '/orphan-a', '/orphan-b']:
            if debugfs(before, 'cat '+name) != debugfs(after, 'cat '+name):
                raise ValueError('C workload modified unrelated file '+name)
    else:
        # The full deployment also passes SystemVolume.verify on every boot.
        for directory in ('/home', '/home/browser', '/tmp'):
            original = debugfs(before, 'ls -p '+directory)
            if not original or original != debugfs(after, 'ls -p '+directory):
                raise ValueError('C workload modified deployment directory '+directory)
    for name in ['/', '/lost+found', *([] if git or sqlite_step in (0,1) or profile_step==0 else ['/native'])]:
        if debugfs(before, 'ls -p '+name) != debugfs(after, 'ls -p '+name):
            raise ValueError('C workload left namespace changes at '+name)
    with before.open('rb') as a, after.open('rb') as b:
        a.seek(1024); b.seek(1024); old, new = a.read(1024), b.read(1024)
    if not git and sqlite_step not in (0,1) and profile_step!=0 and old[12:20] != new[12:20]:
        raise ValueError('C workload leaked blocks or inodes')
    if struct.unpack_from('<I', new, 96)[0] & 4 or struct.unpack_from('<I', new, 232)[0]:
        raise ValueError('C workload left recovery or orphan state')
    if profile_step==0:
        entries=[line.split('/') for line in debugfs(after,'ls -p /native').decode().splitlines() if line.startswith('/')]
        if {row[5] for row in entries}!={'.','..','profile-a','profile-b'}:raise ValueError('unexpected profile namespace')
        for row in entries:
            if row[5] in ('profile-a','profile-b') and (int(row[2],8)&0o177777!=0o40700 or row[3:5]!=['1000','1000']):
                raise ValueError('profile directory privacy mismatch')
        directory=Path(tempfile.mkdtemp(prefix='profile-oracle-',dir=after.parent))
        for name in ('profile-a','profile-b'):
            contents={line.split('/')[5] for line in debugfs(after,'ls -p /native/'+name).decode().splitlines() if line.startswith('/')}
            if contents!={'.','..','Storage.db'}:raise ValueError('unexpected profile database files')
            extracted=directory/(name+'.db');extracted.write_bytes(debugfs(after,'cat /native/'+name+'/Storage.db'))
            with sqlite3.connect(extracted.as_uri()+'?mode=ro',uri=True) as db:
                if db.execute('PRAGMA integrity_check').fetchall()!=[('ok',)]:raise ValueError('profile database integrity')
                expected=name=='profile-a'
                if db.execute('SELECT storage_endpoint,storage_key,bottle_key,bottle_value FROM WebStorage').fetchall()!=([(2,'https://a.example','key','persistent-value')] if expected else []):
                    raise ValueError('profile localStorage contents/isolation')
                if db.execute('SELECT name,value,domain,path,secure,http_only,persistent FROM Cookies').fetchall()!=([('token','owned','a.example','/',1,1,1)] if expected else []):
                    raise ValueError('profile cookie contents/isolation')
                if db.execute('SELECT domain,include_sub_domains FROM HSTSPolicies').fetchall()!=([('a.example',1)] if expected else []):
                    raise ValueError('profile HSTS contents/isolation')
        print('Upstream profile schemas, stored contents and profile separation independently verified')
    if sqlite_step in (0,1):
        entries={line.split('/')[5] for line in debugfs(after,'ls -p /native').decode().splitlines() if line.startswith('/')}
        if entries!={'.','..','profile.db', *(['profile.db-journal'] if sqlite_step==1 else [])}:raise ValueError('unexpected SQLite persistent namespace')
        # Never recover the guest image or overwrite earlier oracle evidence.
        directory=Path(tempfile.mkdtemp(prefix='sqlite-oracle-',dir=after.parent))
        extracted=directory/'profile.db'
        database=debugfs(after,'cat /native/profile.db')
        extracted.write_bytes(database)
        if sqlite_step==1:
            journal=debugfs(after,'cat /native/profile.db-journal')
            if len(journal)<512 or journal[:8]!=bytes.fromhex('d9d505f920a163d7'):
                raise ValueError('missing hot SQLite journal header')
            # Recover a copy; retain the exact raw main file and journal too.
            (directory/'before.db').write_bytes(database)
            (directory/'before.db-journal').write_bytes(journal)
            (directory/'profile.db-journal').write_bytes(journal)
        with sqlite3.connect(extracted.as_uri()+'?mode='+('rw' if sqlite_step==1 else 'ro'),uri=True) as db:
            if db.execute('PRAGMA integrity_check').fetchall()!=[('ok',)]:raise ValueError('SQLite integrity check failed')
            rows=db.execute('SELECT origin,value FROM profile ORDER BY origin').fetchall()
            if rows!=[('https://a.example',bytes.fromhex('000102ff')),('https://b.example',bytes.fromhex('040506')),('https://c.example',bytes(131089))]:
                raise ValueError('SQLite persisted contents mismatch')
        if sqlite_step==1:
            if extracted.read_bytes()==database:raise ValueError('hot journal test did not restore any spilled main-file pages')
            if (directory/'profile.db-journal').exists():raise ValueError('SQLite recovery did not remove hot journal')
        print('Persisted native SQLite database independently decoded and verified')
    if git:
        if debugfs(after, 'cat /native/repository/HEAD') != b'ref: refs/heads/main\n':
            raise ValueError('Git did not initialize the expected branch')
        entries = {line.split('/')[5] for line in debugfs(after, 'ls -p /native').decode().splitlines() if line.startswith('/')}
        if entries != {'.', '..', 'repository', *(['git-command','git-payload','git-output'] if step is not None else []), *(['checkout'] if step is not None and step>=5 else [])}:
            raise ValueError('unexpected Git workload namespace')
        if step is not None:
            if debugfs(after,'cat /native/git-command')!=git_command(step) or debugfs(after,'cat /native/git-payload')!=git_payload():
                raise ValueError('Git modified harness inputs')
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
        if step is not None and step>=1:
            content=subprocess.check_output(['git','--git-dir='+str(repo),'cat-file','blob',git_object()],env=env)
            if content!=git_payload():raise ValueError('Git object contents mismatch')
            print('Native Git object independently decoded and compared byte for byte')
        if step is not None and step>=1:
            expected={1:(git_object()+'\n').encode(),2:git_payload(),3:b'',4:(git_tree()+'\n').encode(),5:b'',6:b'A  tracked.bin\n'}[step]
            if debugfs(after,'cat /native/git-output')!=expected:raise ValueError('native Git command output mismatch')
        if step is not None and step>=3:
            index=subprocess.check_output(['git','--git-dir='+str(repo),'ls-files','--stage'],env=env)
            if index!=('100644 '+git_object()+' 0\ttracked.bin\n').encode():raise ValueError('native Git index mismatch')
            if (repo/'index.lock').exists():raise ValueError('Git left index lock')
        if step is not None and step>=4:
            tree=subprocess.check_output(['git','--git-dir='+str(repo),'cat-file','tree',git_tree()],env=env)
            if tree!=git_tree_data():raise ValueError('native Git tree mismatch')
        if step is not None and step>=5:
            files=[line.split('/') for line in debugfs(after,'ls -p /native/checkout').decode().splitlines() if line.startswith('/')]
            if {r[5] for r in files}!={'.','..','tracked.bin'} or [r[2] for r in files if r[5]=='tracked.bin']!=['100644']:
                raise ValueError('checkout names or mode mismatch')
            if debugfs(after,'cat /native/checkout/tracked.bin')!=git_payload():raise ValueError('checkout content mismatch')
            print('Native Git index, tree and checked-out file independently verified')
        print('Independent host Git fsck and bare repository metadata verified')
    elif sqlite_step not in (0,1) and profile_step!=0:
        print('C workload namespace and allocation counts verified')
    print('Unrelated content and clean mount verified')


if __name__ == '__main__':
    if '--system' in sys.argv:
        sys.argv.remove('--system')
        WORKLOAD_ROOT = '/native/fs-qualification'
    if sys.argv[1] == '--prepare-system':
        image = Path(sys.argv[2])
        if 'Type: directory' in debugfs(image, 'stat /native').decode():
            raise ValueError('filesystem qualification directory already exists in deployment')
        debugfs(image, 'mkdir /native', True)
        for field,value in [('uid',1000),('gid',1000),('mode','040700')]:
            debugfs(image, f'set_inode_field /native {field} {value}', True)
        fsck(image)
    elif sys.argv[1] == '--prepare': prepare(Path(sys.argv[2]))
    elif sys.argv[1] == '--git-command': prepare_git_command(Path(sys.argv[2]),int(sys.argv[3]))
    else: verify(Path(sys.argv[1]), Path(sys.argv[2]), git=sys.argv[3:4]==['--git'],step=int(sys.argv[4]) if sys.argv[3:4]==['--git'] and len(sys.argv)>4 else None,sqlite_step=int(sys.argv[4]) if sys.argv[3:4]==['--sqlite'] else None,profile_step=int(sys.argv[4]) if sys.argv[3:4]==['--profile'] else None)
