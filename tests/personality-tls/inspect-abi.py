#!/usr/bin/env python3
"""Read the existing x86 target object on Spark2; do not build or execute it."""
from pathlib import Path
import hashlib
import json
import socket
import struct
import subprocess
assert socket.gethostname() == 'spark-a862'
root = Path(__file__).resolve().parents[2]
obj = Path.home() / 'Projects/AluminOS-cxx-entry/build/x86_64-native-entry-sections-04/sysdeps_aluminos_glue.cpp.o'
data = obj.read_bytes()
assert data[:6] == b'\x7fELF\x02\x01'
assert struct.unpack_from('<H', data, 18)[0] == 62  # EM_X86_64
shoff = struct.unpack_from('<Q', data, 40)[0]
entsize, count, names_index = struct.unpack_from('<HHH', data, 58)
sections = [struct.unpack_from('<IIQQQQIIQQ', data, shoff + i * entsize) for i in range(count)]
names = sections[names_index]
strings = data[names[4]:names[4]+names[5]]
section = next(s for s in sections if strings[s[0]:].split(b'\0', 1)[0] == b'.rodata.aluminos_libc_tcb_layout_v1')
assert section[5] == 18 * 8
values = struct.unpack_from('<18Q', data, section[4])
assert values == (1, 152, 8, 0, 0, 8, 16, 24, 28, 40, 48, 112, 120, 128, 136, 144, 16, 1024)
evidence = root / 'tests/personality-tls/evidence'
(evidence / 'compiled-descriptor.json').write_text(json.dumps({
    'object': str(obj), 'sha256': hashlib.sha256(data).hexdigest(),
    'elf_machine': 62, 'section': '.rodata.aluminos_libc_tcb_layout_v1',
    'uint64_members_in_header_order': values,
    'method': 'ELF64 little-endian section extraction; no build or execution',
}, indent=2) + '\n')
(evidence / 'compiled-helper-symbol.txt').write_bytes(subprocess.check_output(['readelf', '-Ws', str(obj)]))
