#!/usr/bin/env python3
"""Repack pinned OFL Unifont glyphs; no drawing, interpolation or font parser at boot."""
import gzip
import hashlib
import json
from pathlib import Path
import sys

PINS = {
    'unifont-18.0.01.hex.gz': 'e66385c79a0b8b24a466f3129930e08a966a935b4bf3b28c6bb17a9df9bf791d',
    'plane00-unassigned.hex': '7795a8954df935d9fbb7a424781858bcfb12c0812a7d04a0f3a3544bffa04089',
}
RANGES = [(0x3000, 0xA000), (0xF900, 0xFB00), (0xFF00, 0xFFF0)]

def build(directory):
    for name, expected in PINS.items():
        if hashlib.sha256((directory/name).read_bytes()).hexdigest() != expected:
            raise ValueError('font source pin mismatch: '+name)
    excluded = {int(line.split(':')[0], 16) for line in (directory/'plane00-unassigned.hex').read_text().splitlines() if line.strip()}
    glyphs = {}
    for line in gzip.decompress((directory/'unifont-18.0.01.hex.gz').read_bytes()).decode('ascii').splitlines():
        code, bits = line.split(':')
        code = int(code, 16)
        if code in glyphs: raise ValueError('duplicate glyph')
        glyphs[code] = bytes.fromhex(bits)
    result = bytearray()
    count = 0
    for start, end in RANGES:
        for code in range(start, end):
            bits = glyphs.get(code)
            if bits is None or code in excluded:
                result.extend(bytes(33))
            else:
                if len(bits) not in (16, 32): raise ValueError('unsupported glyph width')
                width = len(bits)//2
                # One width byte + 16 big-endian rows, high bit is leftmost.
                if width == 8:
                    bits = b''.join(bytes((row, 0)) for row in bits)
                result.append(width)
                result.extend(bits)
                count += 1
    return bytes(result), count

if __name__ == '__main__':
    directory = Path(sys.argv[1])
    data, count = build(directory)
    output = directory/'aluminos-cjk-bitmap.bin'
    if len(sys.argv) == 3 and sys.argv[2] == '--check':
        if output.read_bytes() != data: raise SystemExit('packed font differs')
    else:
        output.write_bytes(data)
    print(json.dumps({'glyphs':count,'bytes':len(data),'sha256':hashlib.sha256(data).hexdigest(),'source_sha256':PINS},indent=2))
