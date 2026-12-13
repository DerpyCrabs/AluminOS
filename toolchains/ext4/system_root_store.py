"""Bounded persistent-root transactions; callers hold the existing VFIO flock.

One active root is selected by system-root.json. Older generation images and all
failed candidates remain evidence. No application-specific OS is constructed.
"""
import hashlib
import errno
import fcntl
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
from browser_volume import LIMIT as RESOURCE_LIMIT, run, debug, verify

PAKS = {'native/quake/id1/pak0.pak', 'native/quake/id1/pak1.pak'}
COMMAND = 'native/quake-command'
INITIAL_ROOT_BYTES = 128 * 1024 * 1024


def root_image_stat(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_size < INITIAL_ROOT_BYTES or info.st_size % 4096:
        raise ValueError('invalid owned system root')
    return info


def copy_owned(source, destination):
    """Exclusive candidate creation; never overwrite a run or user file."""
    info=root_image_stat(source)
    with source.open('rb') as before, os.fdopen(os.open(destination,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600),'wb') as after:
        try:
            fcntl.ioctl(after.fileno(),0x40049409,before.fileno())  # Linux FICLONE
        except OSError as error:
            if error.errno not in (errno.EOPNOTSUPP,errno.EXDEV,errno.EINVAL,errno.ENOTTY):
                raise
            after.truncate(0);after.seek(0);before.seek(0)
            shutil.copyfileobj(before,after,1024*1024)
        os.fchown(after.fileno(),info.st_uid,info.st_gid)
        after.flush();os.fsync(after.fileno())


def private_paks(assets):
    """Validate names and capacity before reading private licensed payloads."""
    assets=Path(assets);sources={}
    for leaf in ('pak0.pak','pak1.pak'):
        matches=[path for path in assets.iterdir() if path.name.lower()==leaf and path.is_file()]
        if len(matches)!=1:raise ValueError('missing or ambiguous '+leaf)
        sources['native/quake/id1/'+leaf]=matches[0]
    if sum(path.stat().st_size for path in sources.values())>96*1024*1024:
        raise ValueError('private game asset capacity')
    payloads={}
    for name,source in sources.items():
        with source.open('rb') as stream:payload=stream.read(96*1024*1024+1)
        payloads[name]=payload
    if sum(map(len,payloads.values()))>96*1024*1024 or any(not data.startswith(b'PACK') for data in payloads.values()):
        raise ValueError('invalid private game assets')
    return payloads


def resource_name(name):
    return (isinstance(name,str) and name.startswith(('res/', 'licenses/'))
            and re.fullmatch(r'[A-Za-z0-9_.+/-]+',name) is not None
            and str(PurePosixPath(name))==name
            and all(part not in ('.','..') for part in name.split('/')))


def previous_resources(image,receipt,current,current_digest):
    """Same-digest sessions bootstrap ownership pins without an extra old bundle."""
    if receipt['resources_sha256']==current_digest:return current
    pins=receipt.get('resources_files_sha256')
    if not pins:raise ValueError('resource update requires authenticated previous resource ownership')
    if len(pins)>4096 or any(not resource_name(name) for name in pins):
        raise ValueError('unsupported previous resource ownership')
    files={}
    remaining = RESOURCE_LIMIT
    for name,digest in pins.items():
        payload=debug(image,'cat /'+name)
        if len(payload) > remaining or hashlib.sha256(payload).hexdigest()!=digest:
            raise ValueError('previous browser resource mismatch')
        files[name]=payload
        remaining -= len(payload)
    # Older receipts recorded only /res. Adopt an existing license only if it
    # exactly matches the file in the authenticated replacement bundle.
    for name, data in current.items():
        if name.startswith('licenses/') and name not in files and resource_name(name):
            if 'Inode:' in debug(image, 'stat /'+name).decode() and debug(image, 'cat /'+name) == data:
                files[name] = data
    if sum(map(len,files.values()))>RESOURCE_LIMIT:raise ValueError('previous resource capacity')
    return files


def update_resources(before,candidate,old,new,installed,evidence):
    """Replace only authenticated browser-owned /res leaves in a copied root."""
    if (not old or not new or len(old)>4096 or len(new)>4096
            or any(not resource_name(name) for name in old|new)
            or any(not isinstance(data,bytes) for data in list(old.values())+list(new.values()))
            or sum(map(len,new.values()))>RESOURCE_LIMIT):
        raise ValueError('unsupported browser resource update')
    verify(before,old|installed)
    old_dirs={str(parent) for name in old for parent in PurePosixPath(name).parents if str(parent)!='.'}
    new_dirs={str(parent) for name in new for parent in PurePosixPath(name).parents if str(parent)!='.'}
    # A new leaf/directory must not commandeer unrelated data or change kinds.
    for name in new:
        details=debug(before,'stat /'+name).decode()
        if 'Inode:' in details and name not in old:
            raise ValueError('resource update conflicts with unowned path: '+name)
    for name in new_dirs:
        details=debug(before,'stat /'+name).decode()
        if 'Inode:' in details and (name not in old_dirs or 'Type: directory' not in details):
            raise ValueError('resource update conflicts with unowned directory: '+name)
    copy_owned(before,candidate)
    for name in sorted(old.keys()-new.keys()):
        run(['debugfs','-w','-R','rm /'+name,str(candidate)])
        if 'Inode:' in debug(candidate,'stat /'+name).decode():raise ValueError('old resource not removed')
    for name in sorted(new_dirs,key=lambda item:(item.count('/'),item)):
        if name not in old_dirs:
            run(['debugfs','-w','-R','mkdir /'+name,str(candidate)])
            for field,value in [('uid',0),('gid',0),('mode','040555')]:
                run(['debugfs','-w','-R',f'set_inode_field /{name} {field} {value}',str(candidate)])
    for name,data in new.items():
        if old.get(name)!=data:_write(candidate,name,data,evidence)
    verify(candidate,new|installed)
    return new|installed


def _write(image, name, data, evidence):
    # Only fixed allowlisted guest paths enter debugfs's command language.
    if name not in PAKS|{COMMAND} and not resource_name(name):raise ValueError('unsupported installed file')
    source=evidence/(hashlib.sha256(name.encode()).hexdigest()+'.payload')
    # debugfs receives an unquoted pathname, so reject its metacharacters.
    if not re.fullmatch(r'[A-Za-z0-9_./+-]+',str(source)):raise ValueError('unsafe evidence path')
    with source.open('xb') as output:output.write(data)
    # debugfs may return success for an unsuccessful command; readback and full
    # independent verification below are mandatory.
    if 'Type: regular' in debug(image,'stat /'+name).decode():
        run(['debugfs','-w','-R','rm /'+name,str(image)])
    run(['debugfs','-w','-R','write '+str(source)+' /'+name,str(image)])
    for field,value in [('uid',0),('gid',0),('mode','0100444')]:
        run(['debugfs','-w','-R',f'set_inode_field /{name} {field} {value}',str(image)])
    if debug(image,'cat /'+name)!=data:raise ValueError('installed file readback failed')


def install_paks(before, candidate, payloads, resources, evidence):
    """Explicit host installation/update; profiles and saves stay in copied root."""
    if (set(payloads)!=PAKS or any(not isinstance(data,bytes) or not data.startswith(b'PACK') for data in payloads.values())
            or sum(map(len,payloads.values()))>96*1024*1024):
        raise ValueError('invalid private game assets')
    copy_owned(before,candidate)
    for directory in ('/native/quake','/native/quake/id1'):
        if 'Type: directory' not in debug(candidate,'stat '+directory).decode():
            run(['debugfs','-w','-R','mkdir '+directory,str(candidate)])
        for field,value in [('uid',0),('gid',0),('mode','040555')]:
            run(['debugfs','-w','-R',f'set_inode_field {directory} {field} {value}',str(candidate)])
    for name,data in payloads.items():_write(candidate,name,data,evidence)
    verify(candidate,resources|payloads)
    return resources|payloads


def stage_command(before,candidate,argv,evidence):
    """Runtime request in owned invocation copy; never an installed asset pin."""
    if (not argv or argv[0]!='vkquake' or len(argv)>32
            or any(not isinstance(arg,str) or '\0' in arg or len(arg)>256 for arg in argv)):
        raise ValueError('invalid game runtime request')
    copy_owned(before,candidate)
    command=b'\0'.join(arg.encode() for arg in argv)+b'\0'
    _write(candidate,COMMAND,command,evidence)
    run(['e2fsck','-fn',str(candidate)])


def retire_command(candidate):
    if 'Type: regular' in debug(candidate,'stat /'+COMMAND).decode():
        run(['debugfs','-w','-R','rm /'+COMMAND,str(candidate)])
    if 'Type: regular' in debug(candidate,'stat /'+COMMAND).decode():
        raise ValueError('runtime command not retired')


class SystemRootStore:
    def __init__(self,deployment):
        self.deployment=Path(deployment)
        self.receipt=self.deployment/'system-root.json'

    def active(self,resources_digest=None):
        if self.receipt.is_symlink():raise ValueError('root receipt is a symlink')
        owner=json.loads(self.receipt.read_text())
        leaf=owner['image']
        if not re.fullmatch(r'system-root-[0-9a-f]{32}\.raw',leaf):raise ValueError('invalid root generation')
        path=self.deployment/leaf
        # Legacy receipts describe the original fixed 128 MiB filesystem.
        if root_image_stat(path).st_size != owner.get('size_bytes', INITIAL_ROOT_BYTES):
            raise ValueError('active root size changed')
        if resources_digest is not None and owner['resources_sha256'] != resources_digest:
            raise ValueError('system root resources mismatch')
        return path,owner

    def publish(self,candidate,files,resources_digest,token):
        """Call ONLY after every host validator passes, or explicit install validation.

        Data publication is a single atomic receipt replacement, not a pair of
        root/manifest renames. Pre-publication failures leave the previous root
        active. A crash after replacement selects the complete verified new root.
        """
        if not re.fullmatch('[0-9a-f]{32}',token):raise ValueError('invalid generation')
        candidate=Path(candidate)
        root_image_stat(candidate)
        if self.receipt.exists() or self.receipt.is_symlink():
            active,_=self.active()
            if candidate.samefile(active):
                raise ValueError('publication candidate aliases active system root')
        retire_command(candidate)
        verify(candidate,files)
        generation=self.deployment/f'system-root-{token}.raw'
        copy_owned(candidate,generation)
        owner=dict(image=generation.name,size_bytes=generation.stat().st_size,resources_sha256=resources_digest,
                   installed_sha256={name:hashlib.sha256(data).hexdigest() for name,data in files.items() if name in PAKS},
                   resources_files_sha256={name:hashlib.sha256(data).hexdigest() for name,data in files.items() if resource_name(name)})
        temporary=self.deployment/f'system-root-{token}.json'
        with temporary.open('x') as output:
            json.dump(owner,output,indent=2);output.flush();os.fsync(output.fileno())
        fd=os.open(self.deployment,os.O_RDONLY|os.O_DIRECTORY)
        published=False
        try:
            os.fsync(fd)  # Persist new generation and temporary receipt first.
            os.replace(temporary,self.receipt)
            published=True
            os.fsync(fd)
        except OSError as error:
            if published:
                raise RuntimeError('system root publication uncertain after receipt replacement; inspect active receipt before retrying') from error
            raise
        finally:os.close(fd)
        return owner
