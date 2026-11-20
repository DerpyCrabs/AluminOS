#!/usr/bin/env python3
"""Check actual linked ELF coverage needed by the owned boot mapping manifest."""
import struct
import subprocess
import sys
from pathlib import Path


def check(path):
    data = Path(path).read_bytes()
    assert data[:6] == b'\x7fELF\x02\x01', 'expected little-endian ELF64'
    machine = struct.unpack_from('<H', data, 18)[0]
    assert machine in (62, 183), 'unsupported kernel architecture'
    load_alignment = 2097152 if machine == 183 else 4096
    phoff = struct.unpack_from('<Q', data, 32)[0]
    phsize, phcount = struct.unpack_from('<HH', data, 54)
    assert phsize == 56
    loads = []
    for index in range(phcount):
        kind, flags, offset, va, pa, filesz, memsz, align = struct.unpack_from(
            '<IIQQQQQQ', data, phoff + index * phsize)
        if kind == 1:
            assert align == load_alignment and filesz <= memsz
            assert offset % align == va % align, 'LOAD alignment incongruence'
            assert offset + filesz <= len(data), 'truncated LOAD contents'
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
    shstrndx = struct.unpack_from('<H', data, 62)[0]
    assert shstrndx < shcount
    strings_header = shoff + shstrndx * shsize
    strings_offset, strings_size = struct.unpack_from('<QQ', data, strings_header + 24)
    strings = data[strings_offset:strings_offset + strings_size]
    lifecycle_types = {'.preinit_array': 16, '.init_array': 14, '.fini_array': 15}
    seen_lifecycle = set()
    for index in range(shcount):
        name_offset, kind, flags, va, offset, size, _, _, alignment, entry_size = struct.unpack_from('<IIQQQQIIQQ', data, shoff + index * shsize)
        name = strings[name_offset:strings.index(b'\0', name_offset)].decode()
        if machine == 62 and name == '.requests':
            # Limine MP request ID followed by revision, response pointer and flags.
            mp_id = struct.pack('<QQ', 0x95a67b819a1b857e, 0xa0b61b723b6a73e0)
            requests = data[offset:offset + size]
            position = requests.find(mp_id)
            if position >= 0:
                mp_flags = struct.unpack_from('<Q', requests, position + 32)[0]
                assert mp_flags & 1, 'x86 SMP kernel must advertise x2APIC support to Limine'
        immutable_lifecycle = False
        if name in lifecycle_types:
            assert name not in seen_lifecycle, 'duplicate lifecycle section'
            seen_lifecycle.add(name)
            start = symbols[f'__{name[1:]}_start']
            end = symbols[f'__{name[1:]}_end']
            # LLD emits empty, symbol-only output sections as PROGBITS.
            assert kind == lifecycle_types[name] or (size == 0 and kind == 1), 'incorrect lifecycle section type'
            assert flags in (2, 3), 'unexpected lifecycle section flags'
            assert va == start and va + size == end, 'lifecycle bounds mismatch'
            assert va % 8 == size % 8 == 0 and (size == 0 or alignment >= 8), 'unaligned lifecycle array'
            assert entry_size in (0, 8), 'incorrect lifecycle entry size'
            assert spans[2][0] <= start <= end <= spans[2][1], 'lifecycle outside immutable range'
            assert offset + size <= len(data), 'truncated lifecycle array'
            immutable_lifecycle = True
        if flags & 2 and size:
            matching = [pflags for start, end, pflags in loads if start <= va and va + size <= end]
            assert len(matching) == 1, 'unclassified allocated section'
            assert not flags & 1 or matching[0] & 2 or (immutable_lifecycle and matching[0] == 4), 'writable section in read-only segment'
            assert not flags & 4 or matching[0] & 1, 'executable section in NX segment'
    for name in lifecycle_types:
        start = symbols.get(f'__{name[1:]}_start')
        end = symbols.get(f'__{name[1:]}_end')
        assert start == end or name in seen_lifecycle, 'missing lifecycle section'
    print(f'{path}: page-aligned image sections and full LOAD coverage verified')


if __name__ == '__main__':
    assert len(sys.argv) > 1, 'pass linked kernel ELF paths'
    for argument in sys.argv[1:]:
        check(argument)
