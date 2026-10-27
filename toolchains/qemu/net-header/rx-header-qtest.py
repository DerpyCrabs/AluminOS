#!/usr/bin/env python3
"""Real x86 QEMU qtest PCI/RX regression, no guest or mocked device.

Uses the retained virtio-net-test.c socket-packet framing and libqos modern
PCI common-configuration layout. Only Python's standard library is required.
Each case has a fresh QEMU and bounded socket/process waits.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import time


def case(binary, roms, mode):
    legacy = mode == 'legacy'
    merge = mode == 'merge-two'
    split = mode == 'modern-split'
    with tempfile.TemporaryDirectory(prefix='net-header-qtest.') as td:
        td = Path(td)
        net, peer = socket.socketpair()
        net.settimeout(5)
        args = [str(binary), '-L', str(roms), '-machine', 'q35',
                '-accel', 'qtest', '-m', '64M', '-display', 'none',
                '-nodefaults', '-qtest', f'unix:{td}/qtest,server=on,wait=off',
                '-qtest-log', '/dev/null', '-netdev', f'socket,id=n,fd={peer.fileno()}',
                '-device', 'virtio-net-pci,addr=04.0,netdev=n,romfile=,' +
                ('disable-modern=on' if legacy else 'disable-legacy=on')]
        with (td / 'stderr').open('w+') as err:
            proc = subprocess.Popen(args, pass_fds=[peer.fileno()], stdout=subprocess.DEVNULL, stderr=err)
            peer.close()
            q = socket.socket(socket.AF_UNIX)
            q.settimeout(5)
            try:
                deadline = time.monotonic() + 5
                while True:
                    try:
                        q.connect(str(td / 'qtest'))
                        break
                    except (FileNotFoundError, ConnectionRefusedError):
                        if proc.poll() is not None or time.monotonic() > deadline:
                            err.seek(0)
                            raise RuntimeError(err.read())
                        time.sleep(.01)
                f = q.makefile('rb')

                def cmd(s):
                    q.sendall((s + '\n').encode())
                    line = f.readline().decode().strip()
                    while line.startswith('IRQ '):
                        line = f.readline().decode().strip()
                    assert line.startswith('OK'), (s, line)
                    return line.split()[1:]

                def rd(kind, address):
                    return int(cmd(f'{kind} {address:#x}')[0], 0)

                def wr(kind, address, value):
                    cmd(f'{kind} {address:#x} {value:#x}')

                def pci_read(off, width='l'):
                    wr('outl', 0xcf8, 0x80002000 | (off & ~3))
                    return rd('in' + width, 0xcfc + (off & 3))

                def pci_write(off, value):
                    wr('outl', 0xcf8, 0x80002000 | off)
                    wr('outl', 0xcfc, value)

                def memwrite(address, data):
                    cmd(f'write {address:#x} {len(data):#x} 0x{data.hex()}')

                def memread(address, size):
                    return bytes.fromhex(cmd(f'read {address:#x} {size:#x}')[0][2:])

                assert pci_read(0) & 0xffff == 0x1af4
                if legacy:
                    pci_write(0x10, 0xc001)
                    pci_write(4, 5)
                    wr('outb', 0xc012, 0)
                    wr('outb', 0xc012, 3)
                    wr('outl', 0xc004, 0)
                    wr('outw', 0xc00e, 0)
                    size = rd('inw', 0xc00c)
                    desc = 0x100000
                    avail = desc + size * 16
                    used = (avail + 6 + size * 2 + 4095) & ~4095
                    wr('outl', 0xc008, desc >> 12)
                else:
                    caps = {}
                    off = pci_read(0x34, 'b')
                    visited = set()
                    while off:
                        assert off not in visited
                        visited.add(off)
                        if pci_read(off, 'b') == 9:
                            typ = pci_read(off + 3, 'b')
                            caps[typ] = (pci_read(off + 4, 'b'), pci_read(off + 8), off)
                        off = pci_read(off + 1, 'b')
                    for bar in {caps[1][0], caps[2][0]}:
                        pci_write(0x10 + bar * 4, 0xe0000000 + bar * 0x100000)
                        pci_write(0x14 + bar * 4, 0)
                    pci_write(4, 6)
                    common = 0xe0000000 + caps[1][0] * 0x100000 + caps[1][1]
                    notify = 0xe0000000 + caps[2][0] * 0x100000 + caps[2][1]
                    multiplier = pci_read(caps[2][2] + 16)
                    wr('writeb', common + 20, 0)
                    wr('writeb', common + 20, 3)
                    for selector, feature in [(0, (1 << 15) if merge else 0), (1, 1)]:
                        wr('writel', common, selector)
                        assert rd('readl', common + 4) & feature == feature
                        wr('writel', common + 8, selector)
                        wr('writel', common + 12, feature)
                    wr('writeb', common + 20, 11)
                    assert rd('readb', common + 20) == 11
                    wr('writew', common + 22, 0)
                    assert rd('readw', common + 24) >= 8
                    size = 8
                    wr('writew', common + 24, size)
                    desc, avail, used = 0x100000, 0x101000, 0x102000
                    for offset, address in [(32, desc), (40, avail), (48, used)]:
                        wr('writeq', common + offset, address)
                    wr('writew', common + 28, 1)
                    notify += rd('readw', common + 30) * multiplier

                # Clear rings and poison all receive bytes (including count).
                memwrite(desc, bytes(size * 16))
                memwrite(avail, bytes(6 + size * 2))
                memwrite(used, bytes(6 + size * 8))
                parts = [(0x110000, 11), (0x111000, 117)] if split else (
                    [(0x110000, 32), (0x111000, 128)] if merge else [(0x110000, 128)])
                for index, (address, length) in enumerate(parts):
                    memwrite(address, b'\xa5' * (length + 8))
                    flags = 2 | (1 if split and index == 0 else 0)
                    memwrite(desc + index * 16, struct.pack('<QIHH', address, length, flags, index + 1))
                heads = [0, 1] if merge else [0]
                memwrite(avail + 2, struct.pack('<H', len(heads)))
                memwrite(avail + 4, struct.pack('<' + 'H' * len(heads), *heads))
                if legacy:
                    wr('outb', 0xc012, 7)
                    wr('outw', 0xc010, 0)
                else:
                    wr('writeb', common + 20, 15)
                    wr('writew', notify, 0)
                packet = bytes.fromhex('ffffffffffff52540012345688b5') + bytes(range(46))
                net.sendall(struct.pack('!I', len(packet)) + packet)
                deadline = time.monotonic() + 5
                while rd('readw', used + 2) != len(heads):
                    assert time.monotonic() < deadline, 'RX used-ring timeout'
                    time.sleep(.001)
                entries = [struct.unpack('<II', memread(used + 4 + i * 8, 8)) for i in range(len(heads))]
                header_size = 10 if legacy else 12
                assert [e[0] for e in entries] == heads, entries
                assert sum(e[1] for e in entries) == header_size + len(packet), entries
                received = b''.join(memread(a, n) for a, n in parts)
                assert received[:10] == bytes(10), received[:12].hex()
                assert received[header_size:header_size + len(packet)] == packet
                for address, length in parts:
                    assert memread(address + length, 8) == b'\xa5' * 8, 'descriptor overrun'
                # Legacy payload begins at byte 10: count write must not corrupt it.
                count = None if legacy else struct.unpack_from('<H', received, 10)[0]
                expected = None if legacy else len(heads)
                result = {'case': mode, 'header': received[:header_size].hex(),
                          'num_buffers': count, 'expected': expected,
                          'used': entries, 'payload_ok': True, 'guards_ok': True,
                          'pass': count == expected}
                print(json.dumps(result), flush=True)
                return result['pass']
            finally:
                q.close()
                net.close()
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('root', type=Path)
    args = parser.parse_args()
    assert socket.gethostname().split('.')[0] == 'spark-a862', 'Spark2 only'
    binary = args.root / 'build/qemu-system-x86_64'
    print(json.dumps({'binary': str(binary), 'sha256': hashlib.sha256(binary.read_bytes()).hexdigest()}), flush=True)
    results = [case(binary, args.root / 'src/qemu-8.2.2/pc-bios', mode)
               for mode in ['modern-single', 'modern-split', 'merge-two', 'legacy']]
    raise SystemExit(0 if all(results) else 1)
