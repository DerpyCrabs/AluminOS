# SPDX-License-Identifier: GPL-2.0-only
"""Read-only e2fsprogs oracle for the native namespace VM scenario.

Checks semantic results independently of AluminOS codecs. This is not a
whole-image byte oracle or a power-loss test; model tests cover crash cuts.
"""
from pathlib import Path
import hashlib
import re
import struct
import subprocess
import sys


def prepare(image):
    # Explicit formatting of the fresh test journal, never an implicit writer
    # upgrade or recovery of an existing filesystem. e2fsprogs checks the result.
    import ctypes as C
    import ctypes.util
    crc = C.CDLL(ctypes.util.find_library('ext2fs')).ext2fs_crc32c_le
    crc.argtypes = [C.c_uint32, C.c_void_p, C.c_size_t]
    crc.restype = C.c_uint32
    query = subprocess.run(['debugfs', '-R', 'bmap <8> 0', str(image)], capture_output=True, check=True)
    address = int(query.stdout) * 4096
    with image.open('r+b') as disk:
        disk.seek(1024)
        superblock = disk.read(1024)
        assert not struct.unpack_from('<I', superblock, 96)[0] & 4
        disk.seek(address)
        header = bytearray(disk.read(4096))
        assert struct.unpack_from('>I', header)[0] == 0xc03b3998
        assert struct.unpack_from('>I', header, 28)[0] == 0
        assert struct.unpack_from('>III', header, 36) == (0, 0, 0)
        struct.pack_into('>I', header, 40, 17)  # revoke + checksum v3
        header[80] = 4  # CRC32C
        struct.pack_into('>I', header, 252, 0)
        struct.pack_into('>I', header, 252, crc(0xffffffff, bytes(header[:1024]), 1024))
        disk.seek(address)
        disk.write(header)
        disk.flush()
        import os
        os.fsync(disk.fileno())
    subprocess.run(['e2fsck', '-fn', str(image)], check=True)


def verify(before, after):
    def debug(image, command):
        run = subprocess.run(['debugfs', '-R', command, str(image)], capture_output=True, check=True)
        print(command, len(run.stdout), hashlib.sha256(run.stdout).hexdigest())
        return run.stdout

    def entries(image, path):
        records = debug(image, 'ls -p ' + path).decode().splitlines()
        result = {}
        for line in records:
            if not line:
                continue
            fields = line.split('/')
            assert len(fields) >= 7 and fields[0] == '', line
            number = int(fields[1])
            if number:
                assert fields[5] not in result
                result[fields[5]] = (number, int(fields[2], 8))
        assert '.' in result and '..' in result
        return result

    def superblock(image):
        with image.open('rb') as f:
            f.seek(1024)
            return f.read(1024)

    old, new = superblock(before), superblock(after)
    assert old[104:120] == new[104:120], 'volume identity changed'
    assert not struct.unpack_from('<I', new, 96)[0] & 4, 'volume still dirty'
    assert struct.unpack_from('<I', new, 232)[0] == 0, 'orphan chain not empty'
    for offset, consumed in [(12, 3), (16, 4)]:
        assert struct.unpack_from('<I', old, offset)[0] - struct.unpack_from('<I', new, offset)[0] == consumed, 'allocation leak/count mismatch'
    root_before, root = entries(before, '/'), entries(after, '/')
    assert set(root) == set(root_before) | {'native'}
    assert {name: root[name] for name in root_before} == root_before
    native = entries(after, '/native')
    moved = entries(after, '/native/renamed')
    assert set(native) == {'.', '..', 'renamed', 'hard', 'soft'}
    assert set(moved) == {'.', '..', 'payload'}
    assert native['.'] == root['native'] and native['..'] == root['.']
    assert moved['.'] == native['renamed'] and moved['..'] == native['.']
    assert native['hard'] == moved['payload']
    for entry in [root['native'], native['renamed']]:
        assert entry[1] & 0xf000 == 0x4000
    assert native['hard'][1] & 0xf000 == 0x8000
    assert native['soft'][1] & 0xf000 == 0xa000
    expected = bytes((i * 17 + 3) % 251 for i in range(4096))
    for path in ['/native/renamed/payload', '/native/hard']:
        assert debug(after, 'cat ' + path) == expected, 'payload differs'
    stat = debug(after, 'stat /native/hard')
    assert re.search(rb'Links:\s+2\b', stat), 'hardlink count differs'
    assert b'Fast link dest: "renamed/payload"' in debug(after, 'stat /native/soft')
    assert entries(before, '/lost+found') == entries(after, '/lost+found')
    for path in ['/extent-probe', '/lost+found/nested', '/orphan-a', '/orphan-b']:
        assert debug(before, 'cat ' + path) == debug(after, 'cat ' + path), 'unrelated data changed'
    journal = after.with_name('namespace-journal.bin')
    debug(after, 'dump <8> ' + str(journal))
    with journal.open('rb') as f:
        header = f.read(1024)
    assert struct.unpack_from('>I', header, 0)[0] == 0xc03b3998
    assert struct.unpack_from('>I', header, 28)[0] == 0, 'journal not checkpointed'
    check = subprocess.run(['e2fsck', '-fn', str(after)], capture_output=True)
    print((check.stdout + check.stderr).decode())
    assert check.returncode == 0, 'filesystem integrity check failed'
    print('namespace contents, aliases, dot entries, allocation counts and clean checkpoint verified')


if __name__ == '__main__':
    if sys.argv[1] == '--prepare':
        prepare(Path(sys.argv[2]))
    else:
        verify(Path(sys.argv[1]), Path(sys.argv[2]))
