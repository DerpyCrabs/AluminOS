#!/usr/bin/env python3
"""Stage and verify a physical AluminOS installation before switching Limine."""
import argparse
import ctypes
import ctypes.util
import fcntl
import gzip
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import time

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'ext4'))
import browser_volume as volume

MODULES = {'launch-contract': 'launch-v3', 'boot-time': 'time-v1',
           'https-root.der': 'https-root-v1', 'https-nonce': 'https-nonce-v1',
           'browser-resources.tar': 'browser-resources-v1'}
SHARED = {'root-volume': 'root-volume-v1', 'journal-key': 'journal-key-v1',
          'trial-watchdog': 'trial-watchdog-v1', 'wifi.conf': 'wifi-profile-v1',
          'intel.vbt': 'intel-vbt-v1', 'browser-url': 'browser-url-v1'}
MOUNTS = Path('/proc/mounts')


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def resources(bundle):
    files = volume.resources(bundle, digest(bundle))
    if any(not name.startswith(('res/', 'licenses/')) for name in files):
        raise ValueError('bundle contains paths outside res/ and licenses/')
    return files


def guard_mount(image):
    image = image.resolve(strict=True)
    for line in MOUNTS.read_text().splitlines():
        device = re.sub(r'\\([0-7]{3})', lambda m: chr(int(m[1], 8)), line.split()[0])
        if Path(device).resolve() == image:
            raise ValueError(f'refusing to modify mounted {image}')


def local_ipv4_addresses():
    try:
        out = subprocess.run(['ip', '-4', '-o', 'addr', 'show'], capture_output=True, text=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        return set()
    return {m.group(1) for m in re.finditer(r'\binet\s+(\d+\.\d+\.\d+\.\d+)/', out)}


def guard_journal_peer(host):
    addr = ipaddress.IPv4Address(host)
    if addr.is_loopback or str(addr) in local_ipv4_addresses():
        raise ValueError(f'journal-peer {addr} is a local address on this machine; pass the collector IP or omit --journal-peer')


def guard_esp_mount(root):
    root = root.resolve(strict=True)
    vfat_mounts = []
    for line in MOUNTS.read_text().splitlines():
        fields = line.split()
        if len(fields) < 3:
            continue
        mountpoint = re.sub(r'\\([0-7]{3})', lambda m: chr(int(m[1], 8)), fields[1])
        fstype = fields[2]
        if fstype in ('vfat', 'msdos'):
            resolved = Path(mountpoint).resolve()
            vfat_mounts.append(str(resolved))
            if resolved == root:
                return
    hint = f' (mounted vfat: {", ".join(vfat_mounts)})' if vfat_mounts else ''
    raise ValueError(f'ESP root {root} is not a mounted vfat filesystem{hint}')


def inventory(image):
    files, dirs = {}, {}
    pending = ['']
    while pending:
        parent = pending.pop()
        listing = volume.debug(image, 'ls -p /'+parent)
        if not listing.strip():
            raise ValueError(f'cannot list /{parent}')
        for row in listing.splitlines():
            if not row:
                continue
            _, inode, mode, uid, gid, leaf, size, _ = row.decode().split('/')
            if inode == '0' or leaf in ('.', '..') or (not parent and leaf not in ('res', 'licenses')):
                continue
            if not re.fullmatch(r'[A-Za-z0-9_.+-]+', leaf):
                raise ValueError(f'unsupported resource name {leaf!r}')
            name = f'{parent}/{leaf}' if parent else leaf
            identity = int(mode, 8), int(uid), int(gid)
            if stat.S_ISDIR(identity[0]):
                dirs[name] = identity
                pending.append(name)
            elif parent and stat.S_ISREG(identity[0]):
                files[name] = identity
            else:
                raise ValueError(f'unexpected inode type at /{name}')
    return files, dirs


ADMITTED_JOURNAL_FEATURES = (9, 11, 17, 19)


def read_journal_header(image):
    block = int(volume.debug(image, 'bmap <8> 0'))
    offset = block * 4096
    with image.open('rb') as disk:
        disk.seek(offset)
        header = disk.read(4096)
    if block <= 0 or len(header) != 4096 or struct.unpack_from('>I', header)[0] != 0xc03b3998:
        raise ValueError('invalid JBD2 journal superblock')
    start = struct.unpack_from('>I', header, 28)[0]
    incompat = struct.unpack_from('>I', header, 40)[0]
    return offset, header, start, incompat, header[80]


def verify_ext4_journal(image):
    _, _, start, incompat, csum_type = read_journal_header(image)
    if start:
        raise ValueError('dirty JBD2 journal requires recovery')
    if incompat not in ADMITTED_JOURNAL_FEATURES:
        raise ValueError(f'JBD2 journal requires REVOKE and checksum v2/v3 (features {incompat:#x})')
    if csum_type != 4:
        raise ValueError('JBD2 journal requires CRC32C checksums')


def ensure_ext4_journal_admitted(image):
    offset, header, start, incompat, csum_type = read_journal_header(image)
    if start:
        raise ValueError('dirty JBD2 journal requires recovery')
    if incompat in ADMITTED_JOURNAL_FEATURES:
        if csum_type != 4:
            raise ValueError('JBD2 journal requires CRC32C checksums')
        return
    if incompat not in (0, 8, 10, 16, 18) or any(header[36:40] + header[44:48]):
        raise ValueError(f'unsupported JBD2 journal features (incompat {incompat:#x})')

    library = ctypes.util.find_library('ext2fs')
    if not library:
        raise ValueError('journal upgrade requires libext2fs')
    crc = ctypes.CDLL(library).ext2fs_crc32c_le
    crc.argtypes = [ctypes.c_uint32, ctypes.c_void_p, ctypes.c_size_t]
    crc.restype = ctypes.c_uint32
    header = bytearray(header)
    struct.pack_into('>I', header, 40, 17 if incompat == 0 else incompat | 1)
    header[80] = 4
    struct.pack_into('>I', header, 252, 0)
    struct.pack_into('>I', header, 252, crc(0xffffffff, bytes(header[:1024]), 1024))
    with image.open('r+b') as disk:
        disk.seek(offset)
        disk.write(header)
        disk.flush()
        os.fsync(disk.fileno())


def read_ext4_files(image, names):
    ordered = list(names)
    if not ordered:
        return {}
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
        script = '\n'.join(f'dump /{name} {tmp}/{i}' for i, name in enumerate(ordered)) + '\n'
        volume.run(['debugfs', '-f', '-', str(image)], input=script.encode())
        return {name: (Path(tmp)/str(i)).read_bytes() for i, name in enumerate(ordered)
                if (Path(tmp)/str(i)).is_file()}


def verify_ext4(image, files):
    verify_ext4_journal(image)
    existing, dirs = inventory(image)
    if existing.keys() != files.keys():
        raise ValueError(f'resource set mismatch: {sorted(existing.keys() ^ files.keys())}')
    actual = read_ext4_files(image, files.keys())
    for name, data in files.items():
        if existing[name] != (0o100444, 0, 0) or actual.get(name) != data:
            raise ValueError(f'resource mismatch: {name}')
    if any(identity != (0o40555, 0, 0) for identity in dirs.values()):
        raise ValueError('resource directory metadata mismatch')
    details = volume.debug(image, 'stat /etc/aluminos')
    if (b'Type: directory' not in details or not re.search(rb'Mode:\s+0700\b', details)
            or not re.search(rb'User:\s+1000\s+Group:\s+1000\b', details)):
        raise ValueError('invalid /etc/aluminos')
    volume.run(['e2fsck', '-fn', str(image)])


def sync_ext4_resources(ext4_path, bundle_path):
    image = ext4_path
    guard_mount(image)
    files = resources(bundle_path)
    volume.run(['e2fsck', '-fn', str(image)])
    ensure_ext4_journal_admitted(image)
    existing, dirs = inventory(image)
    required = {str(p) for name in files for p in Path(name).parents if p != Path('.')}
    required.update(dirs.keys() & {'res', 'licenses'})
    candidates = [name for name in files if existing.get(name) == (0o100444, 0, 0)]
    current = read_ext4_files(image, candidates)
    commands = []
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp:
        # Unlink before writing, including metadata-only replacements, so hard
        # links into other namespaces keep their original contents and mode.
        for name in existing.keys() - files.keys():
            commands.append('rm /'+name)
        for name in sorted(dirs.keys() - required, key=lambda n: -n.count('/')):
            commands.append('rmdir /'+name)
        for name in sorted(required):
            if name not in dirs:
                commands.append('mkdir /'+name)
            if dirs.get(name) != (0o40555, 0, 0):
                commands.extend(f'set_inode_field /{name} {field} {value}'
                                for field, value in [('uid', 0), ('gid', 0), ('mode', '040555')])
        for index, (name, data) in enumerate(files.items()):
            if existing.get(name) == (0o100444, 0, 0) and current.get(name) == data:
                continue
            if name in existing:
                commands.append('rm /'+name)
            source = Path(tmp)/str(index)
            source.write_bytes(data)
            commands.append(f'write {source} /{name}')
            commands.extend(f'set_inode_field /{name} {field} {value}'
                            for field, value in [('uid', 0), ('gid', 0), ('mode', '0100444')])
        if commands:
            volume.run(['debugfs', '-w', '-f', '-', str(image)], input=('\n'.join(commands)+'\n').encode())
    volume.prepare_desktop_config_directory(image)
    verify_ext4(image, files)


def references(config, root):
    for line in config.splitlines():
        match = re.match(r'^\s*(path|module_path)\s*:\s*(.*?)\s*$', line)
        if match:
            raw = match[2]
            compressed = raw.startswith('$')
            rest = raw[1:] if compressed else raw
            path = rest.removeprefix('boot():/')
            if path == rest or not path or '..' in Path(path).parts:
                raise ValueError(f'invalid Limine reference {line}')
            target = (root/path).resolve()
            target.relative_to(root)
            yield match[1], target, compressed


def verify(config, root, image):
    paths = list(references(config, root))
    kernels = [(p, compressed) for key, p, compressed in paths if key == 'path']
    if len(kernels) != 1:
        raise ValueError('expected exactly one kernel path')
    for _, path, _ in paths:
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f'missing or empty {path}')
    kernel_path, kernel_compressed = kernels[0]
    with kernel_path.open('rb') as stream:
        magic = stream.read(4)
    if kernel_compressed:
        if magic[:2] != b'\x1f\x8b':
            raise ValueError(f'compressed Limine kernel path is not gzip: {kernel_path}')
    elif magic[:2] == b'\x1f\x8b':
        raise ValueError(f'gzip kernel requires $boot():/ prefix in limine.conf: {kernel_path}')
    if image:
        bundles = [p for key, p, _ in paths if key == 'module_path' and p.name == 'browser-resources.tar']
        if len(bundles) != 1:
            raise ValueError('expected one browser resource module')
        verify_ext4(image, resources(bundles[0]))
    return dict(verified=True, references=len(paths))


def guard_bootnext(entry):
    if not re.fullmatch('[0-9A-Fa-f]{4}', entry):
        raise ValueError('invalid UEFI boot entry')
    listing = volume.run(['efibootmgr']).decode()
    order = re.search(r'^BootOrder:\s*([0-9a-f]{4}(?:,[0-9a-f]{4})*)\s*$', listing, re.I | re.M)
    if not order or order[1].split(',')[0].upper() == entry.upper():
        raise ValueError('unsafe or missing BootOrder')
    if not re.search(r'^Boot'+entry+r'(?:\*|\s)', listing, re.I | re.M):
        raise ValueError('unknown UEFI boot entry')


def install(args, esp, root):
    fat = args.deployment
    if (fat/'fat').is_dir():
        fat = fat/'fat'
    if args.ext4:
        guard_mount(args.ext4)
    if args.bootnext:
        guard_bootnext(args.bootnext)
    bundle = fat/'browser-resources.tar'
    resources(bundle)
    config_path = esp/'limine.conf'
    old = config_path.read_bytes() if config_path.exists() else b''
    previous = {p.relative_to(esp).parts[0] for _, p, _ in references(old.decode(), root)
                if p.is_relative_to(esp) and p != esp}
    now = int(time.time())
    kernel = fat/'kernel'
    kernel_hash = digest(kernel)
    peer = None
    if args.journal_peer:
        host, port = args.journal_peer.rsplit(':', 1)
        if not 1 <= int(port) <= 65535:
            raise ValueError('invalid journal peer port')
        guard_journal_peer(host)
        peer = ipaddress.IPv4Address(host).packed + int(port).to_bytes(2, 'big')
    elif (esp/'journal-peer').exists():
        peer = (esp/'journal-peer').read_bytes()
        if len(peer) != 6:
            raise ValueError('invalid existing journal-peer')
    with tempfile.TemporaryDirectory() as tmp:
        source = kernel
        if args.compress_kernel:
            source = Path(tmp)/'kernel.gz'
            compressor = shutil.which('pigz') or shutil.which('gzip')
            if compressor:
                with kernel.open('rb') as src, source.open('wb') as dst:
                    subprocess.run([compressor, '-1', '-c'], stdin=src, stdout=dst, check=True)
            else:
                with kernel.open('rb') as src, gzip.open(source, 'wb', compresslevel=1) as dst:
                    shutil.copyfileobj(src, dst)
        needed = (16 << 20) + len(old) + source.stat().st_size + sum(
            (fat/name).stat().st_size for name in MODULES if name != 'boot-time') + 8 + len(peer or b'')
        free = shutil.disk_usage(root).free
        if free < needed:
            raise ValueError(f'ESP needs {needed} bytes, {free} available')
        esp.mkdir(parents=True, exist_ok=True)
        gen = esp/f'gen-{time.time_ns()}-{kernel_hash[:10]}'
        gen.mkdir()
        shutil.copyfile(source, gen/source.name)
    modules = dict(MODULES)
    for name in modules:
        if name != 'boot-time':
            shutil.copyfile(fat/name, gen/name)
    (gen/'boot-time').write_bytes(now.to_bytes(8, 'little'))
    if peer:
        (gen/'journal-peer').write_bytes(peer)
        modules['journal-peer'] = 'journal-peer-v1'
    if old:
        (gen/'previous-limine.conf').write_bytes(old)
    manifest = dict(generation=gen.name, kernel_sha256=kernel_hash, resources_sha256=digest(gen/bundle.name),
                    timestamp=now, compressed=args.compress_kernel, watchdog=args.watchdog,
                    ext4=str(args.ext4) if args.ext4 else None)
    (gen/'manifest.json').write_text(json.dumps(manifest)+'\n')
    kernel_prefix = '$boot():/' if args.compress_kernel else 'boot():/'
    lines = ['timeout: 0', '', '/AluminOS', '    protocol: limine',
             f'    path: {kernel_prefix}{(gen/source.name).relative_to(root)}', '    resolution: 1024x768x32']
    shared = {k: v for k, v in SHARED.items() if args.watchdog or k != 'trial-watchdog'}
    for directory, entries in [(gen, modules), (esp, shared)]:
        for name, tag in entries.items():
            path = directory/name
            if directory == gen or path.exists():
                lines.extend([f'    module_path: boot():/{path.relative_to(root)}', f'    module_string: aluminos-{tag}'])
    config = '\n'.join(lines)+'\n'
    verify(config, root, None)
    resources(gen/bundle.name)
    temporary = esp/'limine.conf.tmp'
    temporary.unlink(missing_ok=True)
    temporary.write_text(config)
    for path in [*gen.iterdir(), gen, temporary, esp]:
        fd = os.open(path, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    if args.compress_kernel and (decompressor := shutil.which('pigz') or shutil.which('gzip')):
        proc = subprocess.Popen([decompressor, '-dc', str(gen/source.name)], stdout=subprocess.PIPE)
        try:
            staged_hash = hashlib.file_digest(proc.stdout, 'sha256').hexdigest()
        finally:
            if proc.stdout:
                proc.stdout.close()
        if proc.wait() != 0 or staged_hash != kernel_hash:
            raise ValueError('staged kernel digest mismatch')
    else:
        with (gzip.open(gen/source.name, 'rb') if args.compress_kernel else (gen/source.name).open('rb')) as staged:
            if hashlib.file_digest(staged, 'sha256').hexdigest() != kernel_hash:
                raise ValueError('staged kernel digest mismatch')
    if args.ext4:
        sync_ext4_resources(args.ext4, gen/bundle.name)
        with args.ext4.open('rb') as image:
            os.fsync(image.fileno())
    os.replace(temporary, config_path)
    fd = os.open(esp, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    report = verify(config_path.read_text(), root, args.ext4)
    generations = sorted((p for p in esp.glob('gen-*') if p.is_dir() and not p.is_symlink()),
                         key=lambda p: p.stat().st_mtime_ns, reverse=True)
    keep = {p for p in generations if p.name in previous or p == gen}
    for path in generations:
        if len(keep) < args.retain:
            keep.add(path)
        elif path not in keep:
            shutil.rmtree(path)
    if args.bootnext:
        guard_bootnext(args.bootnext)
        volume.run(['efibootmgr', '--bootnext', args.bootnext])
    return manifest | report


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('deployment', type=Path)
    parser.add_argument('--esp', type=Path, default=Path('/boot/EFI/AluminOS'))
    parser.add_argument('--esp-root', type=Path)
    parser.add_argument('--ext4', type=Path)
    parser.add_argument('--journal-peer')
    parser.add_argument('--compress-kernel', action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument('--watchdog', action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument('--retain', type=int, default=2)
    parser.add_argument('--bootnext')
    parser.add_argument('--verify-only', action='store_true')
    parser.add_argument('--reboot', action='store_true')
    args = parser.parse_args(argv)
    try:
        if args.retain < 1:
            raise ValueError('retain must be at least one')
        esp = args.esp.resolve()
        root = (args.esp_root or next((p.parent for p in esp.parents if p.name.lower() == 'efi'), esp.parent)).resolve(strict=True)
        esp.relative_to(root)
        if not args.esp_root:
            guard_esp_mount(root)
        fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_SH if args.verify_only else fcntl.LOCK_EX)
            report = verify((esp/'limine.conf').read_text(), root, args.ext4) if args.verify_only else install(args, esp, root)
            if not args.verify_only:
                os.fsync(fd)
        finally:
            os.close(fd)
        print(json.dumps(report), flush=True)
        if args.reboot and not args.verify_only:
            # Delay reboot slightly so remote callers receive the verified JSON and clean SSH close.
            try:
                volume.run(['systemd-run', '--no-block', '--on-active=1',
                            '--timer-property=AccuracySec=100ms', 'systemctl', 'reboot'])
            except OSError:
                volume.run(['systemctl', 'reboot', '--no-block'])
        return 0
    except (ValueError, OSError, EOFError, tarfile.TarError) as error:
        print(json.dumps(dict(verified=False, error=str(error))))
        return 1


if __name__ == '__main__':
    sys.exit(main())
