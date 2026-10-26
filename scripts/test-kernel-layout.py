#!/usr/bin/env python3
"""Check actual linked ELF coverage needed by the owned boot mapping manifest."""
import struct
import subprocess
import sys
from pathlib import Path


def check(path):
    data = Path(path).read_bytes()
    assert data[:6] == b'\x7fELF\x02\x01', 'expected little-endian ELF64'
    phoff = struct.unpack_from('<Q', data, 32)[0]
    phsize, phcount = struct.unpack_from('<HH', data, 54)
    assert phsize == 56
    loads = []
    for index in range(phcount):
        kind, flags, offset, va, pa, filesz, memsz, align = struct.unpack_from(
            '<IIQQQQQQ', data, phoff + index * phsize)
        if kind == 1:
            assert align == 4096 and filesz <= memsz
            loads.append((va, va + memsz, flags))
    symbols = {}
    for line in subprocess.check_output(['readelf', '--wide', '--symbols', path], text=True).splitlines():
        fields = line.split()
        if len(fields) == 8 and fields[0].rstrip(':').isdigit():
            symbols[fields[7]] = int(fields[1], 16)
    regions = [('requests', 6), ('text', 5), ('rodata', 4), ('data', 6)]
    spans = []
    for name, flags in regions:
        start = symbols[f'__{name}_start']
        end = symbols[f'__{name}_end']
        assert start % 4096 == end % 4096 == 0, name
        assert start < end, name
        assert (start, end, flags) in loads, (name, 'segment does not exactly cover mapping extent', loads)
        spans.append((start, end))
    assert len(loads) == len(spans), 'unclassified load segment'
    assert all(left[1] == right[0] for left, right in zip(spans, spans[1:])), 'gap or overlap'
    assert symbols['__image_start'] == spans[0][0]
    assert symbols['__image_end'] == spans[-1][1]
    # Every allocated section, including any linker orphan, must be covered.
    shoff = struct.unpack_from('<Q', data, 40)[0]
    shsize, shcount = struct.unpack_from('<HH', data, 58)
    assert shsize == 64
    for index in range(shcount):
        _, _, flags, va, _, size, _, _, _, _ = struct.unpack_from('<IIQQQQIIQQ', data, shoff + index * shsize)
        if flags & 2 and size:
            matching = [pflags for start, end, pflags in loads if start <= va and va + size <= end]
            assert len(matching) == 1, 'unclassified allocated section'
            assert not flags & 1 or matching[0] & 2, 'writable section in read-only segment'
            assert not flags & 4 or matching[0] & 1, 'executable section in NX segment'
    print(f'{path}: page-aligned image sections and full LOAD coverage verified')


if __name__ == '__main__':
    assert len(sys.argv) > 1, 'pass linked kernel ELF paths'
    for argument in sys.argv[1:]:
        check(argument)
