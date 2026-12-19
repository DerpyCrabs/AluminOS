# SPDX-License-Identifier: MIT
"""Create a new disposable browser root from authenticated resources, without mounts."""
import argparse
import hashlib
import io
import os
from pathlib import Path, PurePosixPath
import re
import sqlite3
import subprocess
import tarfile
import tempfile
from namespace_oracle import prepare as prepare_journal

LIMIT = 32 * 1024 * 1024
FEATURES = 'none,has_journal,extent,64bit,metadata_csum,dir_index,filetype,flex_bg,sparse_super,large_file,huge_file,extra_isize'


def desktop_resources(root):
    files = {}
    remaining = LIMIT
    for name in ('res', 'licenses'):
        folder = root/name
        if folder.is_symlink():
            raise ValueError('invalid asset directory')
        for path in sorted(folder.rglob('*')):
            key = path.relative_to(root).as_posix()
            if path.is_symlink() or not re.fullmatch(r'[A-Za-z0-9_.+/-]+', key):
                raise ValueError('invalid desktop asset')
            if path.is_dir():
                continue
            if not path.is_file() or path.stat().st_size > remaining or len(files) >= 4096:
                raise ValueError('desktop asset bounds')
            files[key] = path.read_bytes()
            remaining -= len(files[key])
    if not files:
        raise ValueError('missing desktop assets')
    return files


def desktop_digest(files):
    digest = hashlib.sha256()
    for name, data in sorted(files.items()):
        digest.update(name.encode()+b'\0'+hashlib.sha256(data).digest())
    return digest.hexdigest()


def resources(bundle, digest):
    if bundle.is_dir():
        files = desktop_resources(bundle)
        if desktop_digest(files) != digest:
            raise ValueError('desktop asset mismatch')
        return files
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


def run(argv, *, input=None):
    result = subprocess.run(argv, capture_output=True, input=input)
    if result.returncode:
        raise ValueError('command failed: '+str(argv)+'\n'+(result.stdout+result.stderr).decode(errors='replace'))
    return result.stdout


def debug(image, command):
    return run(['debugfs', '-R', command, str(image)])


def metadata(image, names):
    """One read-only debugfs process, with an explicit boundary per stat reply."""
    names=list(names)
    if any(not re.fullmatch(r'/[A-Za-z0-9_.+/-]*',name) for name in names):
        raise ValueError('unsafe root metadata path')
    output=run(['debugfs','-f','-',str(image)],
               input=''.join('stat '+name+'\n' for name in names).encode())
    rows=output.split(b'debugfs: stat ')
    if rows[0].strip() or len(rows)!=len(names)+1:
        raise ValueError('incomplete root metadata replies')
    result={}
    for name,row in zip(names,rows[1:]):
        prefix=(name+'\n').encode()
        if not row.startswith(prefix):raise ValueError('root metadata reply mismatch')
        result[name]=row[len(prefix):].decode()
    return result


def prepare_desktop_config_directory(image):
    """Provision the settings directory on a new or retained root transaction."""
    for path, uid, mode in (('/etc', 0, '040755'), ('/etc/aluminos', 1000, '040700')):
        stat = debug(image, 'stat '+path)
        if b'Inode:' not in stat:
            commands = (f'mkdir {path}\nset_inode_field {path} uid {uid}\n'
                        f'set_inode_field {path} gid {uid}\nset_inode_field {path} mode {mode}\n')
            run(['debugfs', '-w', '-f', '-', str(image)], input=commands.encode())
            stat = debug(image, 'stat '+path)
        if b'Type: directory' not in stat:
            raise ValueError('invalid desktop configuration directory: '+path)
        if path == '/etc/aluminos' and (not re.search(rb'User:\s+1000\s+Group:\s+1000\b', stat)
                                       or not re.search(rb'Mode:\s+0700\b', stat)):
            raise ValueError('invalid desktop configuration directory ownership')


def verify(image, files):
    run(['e2fsck', '-fn', str(image)])
    for name, payload in files.items():
        if debug(image, 'cat /'+name) != payload:
            raise ValueError('resource content mismatch: '+name)
    identities = {'/': (0, 0, '0755'), '/home': (0, 0, '0755'),
                  '/home/browser': (1000, 1000, '0700'), '/tmp': (0, 0, '01777'),
                  '/native': (0, 0, '0555'),
                  '/native/quake-user': (1000, 1000, '0700')}
    for name in files:
        identities['/'+name] = (0, 0, '0444')
        for parent in PurePosixPath(name).parents:
            if str(parent) != '.': identities['/'+str(parent)] = (0, 0, '0555')
    stats=metadata(image,identities)
    for name, (uid, gid, mode) in identities.items():
        stat = stats[name]
        kind = 'regular' if name[1:] in files else 'directory'
        if (not re.search(r'User:\s+'+str(uid)+r'\s+Group:\s+'+str(gid)+r'\b', stat)
                or not re.search(r'Mode:\s+0*'+mode.lstrip('0')+r'\b', stat)
                or 'Type: '+kind not in stat):
            raise ValueError('root volume identity/mode mismatch: '+name)


def verify_profile(image, nonce=None):
    """Check actual frontend profile initialization, not persistence of page data."""
    base = '/home/browser/profiles/browser'
    stat = debug(image, 'stat '+base).decode()
    if ('Type: directory' not in stat or not re.search(r'Mode:\s+0700\b', stat)
            or not re.search(r'User:\s+1000\s+Group:\s+1000\b', stat)):
        raise ValueError('browser profile identity/mode mismatch')
    payload = debug(image, 'cat '+base+'/Storage.db')
    if not payload.startswith(b'SQLite format 3\0'):
        raise ValueError('browser did not create its SQLite storage database')
    with tempfile.TemporaryDirectory(prefix='browser-profile-oracle-', dir=image.parent) as directory:
        database = Path(directory)/'Storage.db'
        database.write_bytes(payload)
        connection = sqlite3.connect(database.as_uri()+'?mode=ro', uri=True)
        try:
            if connection.execute('PRAGMA integrity_check').fetchall() != [('ok',)]:
                raise ValueError('browser profile SQLite integrity')
            for query in ('SELECT name,value,domain,path FROM Cookies',
                          'SELECT storage_endpoint,storage_key,bottle_key,bottle_value FROM WebStorage',
                          'SELECT domain,include_sub_domains FROM HSTSPolicies'):
                connection.execute(query).fetchall()
            if nonce is not None:
                if not re.fullmatch('[0-9a-f]{32}',nonce): raise ValueError('invalid profile nonce')
                rows=connection.execute("SELECT storage_endpoint,storage_key,bottle_key,bottle_value FROM WebStorage WHERE storage_key='https://aluminos.test' AND bottle_key='aluminos.ext4.restart'").fetchall()
                if rows != [(2,'https://aluminos.test','aluminos.ext4.restart',nonce)]:
                    raise ValueError('persisted page localStorage mismatch')
                cookies=connection.execute("SELECT name,value,domain,path,secure,http_only,persistent FROM Cookies WHERE domain='aluminos.test' AND path='/' AND name IN ('client_token','server_token') ORDER BY name").fetchall()
                if cookies != [('client_token',nonce,'aluminos.test','/',1,0,1),('server_token',nonce,'aluminos.test','/',1,1,1)]:
                    raise ValueError('persisted page cookies mismatch')
                if connection.execute("SELECT domain,include_sub_domains FROM HSTSPolicies WHERE domain='aluminos.test'").fetchall() != [('aluminos.test',1)]:
                    raise ValueError('persisted page HSTS mismatch')
        finally:
            connection.close()


def create(bundle, digest, output, *, installed_files=None):
    files = resources(bundle, digest)  # Validate before creating output.
    installed_files = installed_files or {}
    allowed = {'native/quake/id1/pak0.pak', 'native/quake/id1/pak1.pak', 'native/quake-command'}
    if (set(installed_files) - allowed or any(not isinstance(data, bytes) for data in installed_files.values())
            or sum(map(len, installed_files.values())) > 97 * 1024 * 1024
            or any(name.split('/')[0] == 'native' for name in files)):
        raise ValueError('invalid installed application data')
    files.update(installed_files)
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
        (root/'native/quake-user').mkdir(parents=True)
        run(['mke2fs', '-t', 'ext4', '-F', '-b4096', '-I256', '-O', FEATURES,
             '-E', 'lazy_itable_init=0,lazy_journal_init=0,root_owner=0:0', '-d', str(root), str(output)])
        commands = []
        for path in sorted(root.rglob('*')):
            name = '/'+path.relative_to(root).as_posix()
            uid = 1000 if name in ('/home/browser', '/native/quake-user') else 0
            mode = '0100444' if path.is_file() else '040555'
            if name == '/home': mode = '040755'
            if name in ('/home/browser', '/native/quake-user'): mode = '040700'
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
    parser.add_argument('--verify', action='store_true')
    parser.add_argument('--profile', action='store_true')
    parser.add_argument('--nonce')
    parser.add_argument('bundle', type=Path)
    parser.add_argument('digest')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    if args.profile and not args.verify: parser.error('--profile requires --verify')
    if args.nonce and not args.profile: parser.error('--nonce requires --profile')
    if args.verify: verify(args.output, resources(args.bundle, args.digest))
    else: create(args.bundle, args.digest, args.output)
    if args.profile: verify_profile(args.output,args.nonce)
