#!/usr/bin/env python3
"""Create a NEW disposable GPT disk; never install into a mounted/shared ESP.

GPT layout follows UEFI 2.10 chapter 5:
https://uefi.org/specs/UEFI/2.10/05_GUID_Partition_Table_Format.html
 All persistent AluminOS boot files live
under EFI/AluminOS. EFI/BOOT is populated only in this newly created image.
"""
import argparse
import array
import ctypes
import errno
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import tempfile
import uuid
import zlib

SECTOR = 512
ALIGN = 2048
ESP_TYPE = uuid.UUID('c12a7328-f81f-11d2-ba4b-00a0c93ec93b')
DATA_TYPE = uuid.UUID('0fc63daf-8483-4772-8e79-3d69d8477de4')
NAMESPACE = uuid.UUID('e63dbd62-dc45-47d9-bdaf-a561529f97ce')


# Linux inode flags: NOCOMPRESS does not disable Btrfs CoW or data checksums.
# NOCOW would also disable checksums and is deliberately never introduced here.
BTRFS_SUPER_MAGIC = 0x9123683e
FS_COMPR_FL = 0x00000004
FS_NOCOMP_FL = 0x00000400
FS_NOCOW_FL = 0x00800000
FS_IOC_GETFLAGS = 0x80000000 | (struct.calcsize('@l') << 16) | (ord('f') << 8) | 1
FS_IOC_SETFLAGS = 0x40000000 | (struct.calcsize('@l') << 16) | (ord('f') << 8) | 2


def filesystem_magic(fd):
    # Linux statfs starts with native-long f_type. The remaining ABI fields
    # fit in this oversized buffer on both supported 32/64-bit Linux hosts.
    result = ctypes.create_string_buffer(256)
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.fstatfs(ctypes.c_int(fd), ctypes.byref(result)) != 0:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))
    return struct.unpack_from('@l', result)[0] & 0xffffffff


def file_flags(fd, value=None):
    flags = array.array('l', [0 if value is None else value])
    fcntl.ioctl(fd, FS_IOC_GETFLAGS if value is None else FS_IOC_SETFLAGS, flags, True)
    return flags[0]


def configure_raw_image(fd):
    """Set storage policy only on a newly created, empty owned raw image."""
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_size != 0 or info.st_blocks != 0:
        raise ValueError('raw image storage policy requires an empty regular file')
    magic = filesystem_magic(fd)
    policy = dict(filesystem_magic=hex(magic), compression='unchanged-non-btrfs')
    if magic != BTRFS_SUPER_MAGIC:
        return policy
    try:
        before = file_flags(fd)
        desired = (before & ~FS_COMPR_FL) | FS_NOCOMP_FL
        file_flags(fd, desired)
        if file_flags(fd) != desired:
            raise OSError('raw image inode flags did not retain NOCOMPRESS policy')
    except OSError as error:
        raise RuntimeError('cannot disable inherited Btrfs compression for raw image') from error
    policy.update(compression='disabled', inode_flags=desired,
                  copy_on_write='preserved', data_checksums='preserved')
    return policy


def round_up(value, alignment):
    return (value + alignment - 1) // alignment * alignment


def tables(esp_sectors, data_sectors, identity):
    if esp_sectors < 65536 or data_sectors <= 0:
        raise ValueError('invalid partition size')
    esp_start = ALIGN
    data_start = round_up(esp_start + esp_sectors, ALIGN)
    total = round_up(data_start + data_sectors + 33, ALIGN)
    if total >= 1 << 63:
        raise ValueError('image too large')
    disk_id = uuid.uuid5(NAMESPACE, identity)
    entries = bytearray(128 * 128)
    partitions = []
    for index, (kind, start, size, name) in enumerate([
        (ESP_TYPE, esp_start, esp_sectors, 'AluminOS ESP'),
        (DATA_TYPE, data_start, data_sectors, 'AluminOS root'),
    ]):
        unique = uuid.uuid5(disk_id, name)
        struct.pack_into('<16s16sQQQ72s', entries, index*128,
                         kind.bytes_le, unique.bytes_le, start, start+size-1, 0,
                         name.encode('utf-16-le'))
        partitions.append(dict(start=start, sectors=size, guid=str(unique)))
    crc = zlib.crc32(entries)

    def header(current, alternate, array):
        block = bytearray(SECTOR)
        struct.pack_into('<8sIIIIQQQQ16sQIII', block, 0, b'EFI PART', 0x10000,
                         92, 0, 0, current, alternate, 34, total-34,
                         disk_id.bytes_le, array, 128, 128, crc)
        struct.pack_into('<I', block, 16, zlib.crc32(block[:92]))
        return block

    mbr = bytearray(SECTOR)
    struct.pack_into('<B3sB3sII', mbr, 446, 0, b'\0\2\0', 0xee, b'\xff'*3,
                     1, min(total-1, 0xffffffff))
    mbr[510:512] = b'\x55\xaa'
    regions = [(0, mbr), (1, header(1, total-1, 2)), (2, entries),
               (total-33, entries), (total-1, header(total-1, 1, total-33))]
    return regions, dict(sector_bytes=SECTOR, sectors=total,
                         disk_guid=str(disk_id), esp=partitions[0], root=partitions[1])


def open_regular(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        os.close(fd)
        raise ValueError('regular file required: '+str(path))
    return os.fdopen(fd, 'rb')


def copy_extent(source, destination, length):
    """Copy an owned byte range, using independent CoW extents when supported."""
    if length < 0:
        raise ValueError('negative copy range')
    if length == 0:return
    start=source.tell();target=destination.tell()
    if start+length > os.fstat(source.fileno()).st_size:
        raise ValueError('short copy range')
    destination.flush()
    try:
        # FICLONERANGE uses offsets, not the descriptors' current positions.
        fcntl.ioctl(destination.fileno(),0x4020940d,
                    struct.pack('=qQQQ',source.fileno(),start,length,target))
    except OSError as error:
        if error.errno not in (errno.EOPNOTSUPP,errno.EXDEV,errno.EINVAL,errno.ENOTTY):
            raise
        remaining=length
        while remaining:
            data=source.read(min(remaining,1024*1024))
            if not data:raise ValueError('short copy range')
            destination.write(data);remaining-=len(data)
    else:
        source.seek(start+length);destination.seek(target+length)


def boot_files(fat, arch):
    if fat.is_symlink() or not fat.is_dir():
        raise ValueError('owned FAT input directory required')
    files = {}
    for path in sorted(fat.rglob('*')):
        if path.is_symlink():
            raise ValueError('symlink in boot input')
        if path.is_dir():
            continue
        relative = path.relative_to(fat).as_posix()
        # Desktop assets are verified and installed on the ext4 partition.
        if relative.startswith(('res/', 'licenses/')):
            continue
        # Every output is a single file in our private EFI directory. Reject
        # unexpected trees instead of copying another OS's EFI files.
        if '/' in relative:
            if relative != 'EFI/BOOT/'+arch:
                raise ValueError('unexpected EFI input: '+relative)
            relative = arch
        if not relative.isascii() or any(c in relative for c in ':\\\n\r'):
            raise ValueError('unsupported boot filename')
        if relative.casefold() in {name.casefold() for name in files}:
            raise ValueError('duplicate FAT filename')
        with open_regular(path) as stream:
            files[relative] = stream.read()
    if not {'kernel', 'limine.conf', 'launch-contract', arch} <= files.keys():
        raise ValueError('missing boot inputs')
    config = files['limine.conf'].decode('utf-8')
    for line in config.splitlines():
        value = line.strip()
        if value.startswith(('path:', 'module_path:')):
            prefix, address = value.split(':', 1)
            address = address.strip()
            if not address.startswith('boot():/') or address[8:] not in files:
                raise ValueError('boot config references an absent or external file')
    files['limine.conf'] = config.replace('boot():/', 'boot():/EFI/AluminOS/').encode()
    return files


def check_tools():
    missing=[tool for tool in ('mkfs.fat','fsck.fat','mcopy','mmd') if shutil.which(tool) is None]
    if missing: raise ValueError('missing GPT image tools: '+', '.join(missing))


def create(fat, root, output, arch='BOOTX64.EFI'):
    check_tools()
    files = boot_files(fat, arch)
    with open_regular(root) as data:
        size = os.fstat(data.fileno()).st_size
        if size % SECTOR or size < 4096:
            raise ValueError('unaligned or short root volume')
        data.seek(1080)
        if data.read(2) != b'\x53\xef':
            raise ValueError('root volume is not ext4')
        data.seek(0)
        identity = hashlib.file_digest(data, 'sha256').hexdigest()
        for name, value in sorted(files.items()):
            identity += name + ':' + hashlib.sha256(value).hexdigest()+'\n'
        esp_size = round_up(max(64*1024*1024, sum(map(len,files.values()))*2+8*1024*1024), 1024*1024)
        regions, layout = tables(esp_size//SECTOR, size//SECTOR, identity)
        files['root-volume'] = b'ALUMROOT' + uuid.UUID(layout['root']['guid']).bytes_le
        files['limine.conf'] += b'\n    module_path: boot():/EFI/AluminOS/root-volume\n    module_string: aluminos-root-volume-v1\n'
        # Exclusive creation refuses existing files, symlinks and device nodes.
        fd = os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'wb') as disk, tempfile.TemporaryDirectory(prefix='.gpt-', dir=output.parent) as tmp:
            layout['host_image_policy'] = configure_raw_image(disk.fileno())
            tmp = Path(tmp)
            esp = tmp/'esp.raw'
            with esp.open('xb') as stream:
                configure_raw_image(stream.fileno())
                stream.truncate(esp_size)
            subprocess.run(['mkfs.fat', '--invariant', '-F', '32', '-n', 'ALUMINOS', str(esp)], check=True)
            env = dict(os.environ, TZ='UTC', MTOOLS_SKIP_CHECK='0')
            def mtools(tool, *args):
                subprocess.run([tool, '-i', str(esp), *map(str,args)], env=env, check=True)
            mtools('mmd', '::/EFI', '::/EFI/AluminOS', '::/EFI/BOOT')
            staged = tmp/'files'
            staged.mkdir()
            for name, value in files.items():
                source = staged/name
                source.write_bytes(value)
                os.utime(source, (315532800,315532800))
                mtools('mcopy', '-m', source, '::/EFI/AluminOS/'+name)
            # Removable-media fallback exists ONLY in this brand-new image.
            for name in (arch, 'limine.conf'):
                mtools('mcopy', '-m', staged/name, '::/EFI/BOOT/'+name)
            subprocess.run(['fsck.fat', '-n', str(esp)], check=True)
            disk.truncate(layout['sectors']*SECTOR)
            for lba, content in regions:
                disk.seek(lba*SECTOR)
                disk.write(content)
            disk.seek(layout['esp']['start']*SECTOR)
            with esp.open('rb') as stream:
                copy_extent(stream,disk,esp_size)
            data.seek(0)
            disk.seek(layout['root']['start']*SECTOR)
            copy_extent(data,disk,size)
            disk.flush()
            os.fsync(disk.fileno())
    layout['protected_sha256'] = protected_digest(output, layout)
    return layout


def protected_digest(path, layout):
    digest = hashlib.sha256()
    start = layout['root']['start']*SECTOR
    end = start + layout['root']['sectors']*SECTOR
    with open_regular(path) as stream:
        total = os.fstat(stream.fileno()).st_size
        if total != layout['sectors']*SECTOR:
            raise ValueError('disk size changed')
        for offset, length in [(0,start),(end,total-end)]:
            stream.seek(offset)
            while length:
                data = stream.read(min(length,1024*1024))
                if not data: raise ValueError('short protected disk read')
                digest.update(data);length -= len(data)
    return digest.hexdigest()


def extract_root(image, layout, output):
    if protected_digest(image,layout) != layout['protected_sha256']:
        raise ValueError('GPT/ESP or space outside root partition changed')
    with open_regular(image) as source, output.open('xb') as dest:
        configure_raw_image(dest.fileno())
        source.seek(layout['root']['start']*SECTOR)
        copy_extent(source,dest,layout['root']['sectors']*SECTOR)
        dest.flush();os.fsync(dest.fileno())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check-tools', action='store_true')
    parser.add_argument('--fat', type=Path)
    parser.add_argument('--root', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--arch', choices=['BOOTX64.EFI','BOOTAA64.EFI'], default='BOOTX64.EFI')
    args = parser.parse_args()
    if args.check_tools:
        check_tools()
    else:
        if not all((args.fat,args.root,args.output)): parser.error('--fat, --root and --output are required')
        print(json.dumps(create(args.fat,args.root,args.output,args.arch),sort_keys=True))
