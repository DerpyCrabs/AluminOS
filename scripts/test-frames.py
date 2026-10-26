#!/usr/bin/env python3
"""Require completed physical RAM allocation and reuse in a normal guest."""
import sys
from pathlib import Path

for argument in sys.argv[1:]:
    text = Path(argument).read_text(errors='replace')
    marker = 'AluminOS: FRAMES allocate/write/release/reuse=ok'
    assert text.splitlines().count(marker) == 1, 'missing or duplicate frame interaction'
    assert text.index('AluminOS: ACPI reread checksum=ok') < text.index(marker) < text.index('AluminOS: TEST ')
    mapped = 'AluminOS: MAPPINGS add/reject/recover/readback=ok'
    assert text.splitlines().count(mapped) == 1, 'missing or duplicate additive mapping interaction'
    assert text.index(marker) < text.index(mapped) < text.index('AluminOS: TEST ')
    print(f'{argument}: physical RAM writes and reuse verified')
