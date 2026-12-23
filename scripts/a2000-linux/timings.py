"""Read back the reference head's active raster on the assigned guest GA106."""
import mmap
import struct
import sys
import os


def sample(pci):
    def read(attr):
        with open(os.path.join(pci, attr)) as f:
            return f.read().strip()
    if read('vendor') != '0x10de' or read('device') != '0x2531':
        raise ValueError('expected RTX A2000')
    if os.path.basename(os.path.realpath(os.path.join(pci, 'driver'))) != 'nouveau':
        raise ValueError('expected control driver')
    # Only the read-only, armed display state. Skip unowned heads.
    with open(os.path.join(pci, 'resource0'), 'rb') as resource, mmap.mmap(
            resource.fileno(), 0x3000, offset=0x688000, access=mmap.ACCESS_READ) as armed:
        def word(offset):
            return struct.unpack_from('<I', armed, offset)[0]
        for sor in range(4):
            route = word(0x300 + sor * 32)
            if not route & 15:
                continue
            print(f'SOR {sor} {route:#010x}')
            for head in range(4):
                if not route & (1 << head):
                    continue
                for offset in (0x4, 0xc, 0x14, 0x28, 0x48, 0x4c, 0x58, 0x5c,
                               0x64, 0x68, 0x6c, 0x70, 0x80, 0x218):
                    value = word(0x2000 + head * 0x400 + offset)
                    print(f'head {head} {offset:#05x} {value:#010x} ({value & 65535}, {value >> 16})')


if __name__ == '__main__':
    sample(sys.argv[1])
