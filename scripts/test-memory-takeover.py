#!/usr/bin/env python3
"""Require a post-switch whole-tree proof record, not a boot-time intent marker."""
import re
import sys
from pathlib import Path

def check(arch,path):
    text=Path(path).read_text(errors='replace')
    proof=re.findall(r'AluminOS: OWNED-MEMORY roots=(\d+) tables=(\d+) leaves=(\d+) page-size=4096',text)
    assert len(proof)==1, 'missing or duplicate owned-memory proof'
    roots,tables,leaves=map(int,proof[0])
    assert roots==({'aarch64':2,'x86_64':1}[arch])
    assert roots<tables<=512 and leaves>0
    assert text.count('AluminOS: ACPI reread checksum=ok')==1
    assert text.index('AluminOS: OWNED-MEMORY ')<text.index('AluminOS: ACPI reread checksum=ok')<text.index('AluminOS: TEST ')
    assert 'AluminOS: MEMORY ERROR' not in text
    print(f'{path}: post-switch mapping and ACPI evidence verified ({arch})')

if __name__=='__main__':
    if len(sys.argv)<3 or sys.argv[1] not in ('aarch64','x86_64'):
        sys.exit('usage: test-memory-takeover.py ARCH SERIAL_LOG [...]')
    for path in sys.argv[2:]:
        check(sys.argv[1],path)
