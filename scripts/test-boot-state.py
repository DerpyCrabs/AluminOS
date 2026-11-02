#!/usr/bin/env python3
"""Require complete read-only boot-state diagnostics in retained serial logs.

Run on spark-2/3: python3 scripts/test-boot-state.py ARCH SERIAL_LOG [...].
This checks evidence presence, not paging support or takeover correctness.
"""
import re
import sys
from pathlib import Path


def verify(arch, text, browser=False):
    serial = text
    begin = f'AluminOS: BOOT-STATE v1 arch={arch} phase=before-console'
    end = 'AluminOS: BOOT-STATE end support=unvalidated'
    assert serial.count(begin) == 1, 'missing or duplicate boot diagnostics marker'
    assert serial.count(end) == 1, 'missing or duplicate boot diagnostics end'
    start, stop = serial.index(begin), serial.index(end)
    assert start < stop, 'reversed diagnostic markers'
    body = serial[start:stop]
    assert re.search(r'sp-sample=0x[0-9a-f]+ extent=unknown', body), 'missing sampled SP'
    fields = {
        'aarch64': ['CurrentEL', 'TCR_EL1', 'SCTLR_EL1', 'MAIR_EL1',
                    'TTBR0_EL1', 'TTBR1_EL1', 'ID_AA64MMFR0_EL1'],
        'x86_64': ['CR0', 'CR3', 'CR4'],
    }[arch]
    for field in fields:
        assert re.search(rf'\b{field}=0x[0-9a-f]+\b', body), f'missing {field}'
    if arch == 'x86_64':
        for field in ['EFER', 'PAT']:
            assert re.search(rf'\b{field}=(0x[0-9a-f]+|unavailable)\b', body), f'missing {field}'
        assert 'CPUID ' in body and 'pa-bits=' in body and 'nx=' in body and 'pat=' in body
        assert 'MTRR ' in body, 'missing MTRR summary'
    assert 'image-physical=0x' in serial and 'hhdm=0x' in serial, 'missing placement'
    boundary = 'AluminOS: BROWSER entry-result=0 startup=ready' if browser else 'AluminOS: TEST '
    if browser:
        assert serial.count(boundary) == 1 and boundary + '\n' in serial, 'missing or duplicate browser startup'
        assert 'AluminOS: TEST FAIL' not in serial, 'guest failure'
    assert serial.index(end) < serial.index(boundary), 'diagnostics must precede verdict'


def check(arch, path, browser=False):
    text = Path(path).read_text(errors="replace")
    verify(arch, text, browser)
    print(f"{path}: boot-state evidence verified ({arch})")


if __name__ == '__main__':
    browser = len(sys.argv) > 1 and sys.argv[1] == '--browser'
    if browser: del sys.argv[1]
    if len(sys.argv) < 3 or sys.argv[1] not in ('aarch64', 'x86_64'):
        sys.exit('usage: test-boot-state.py {aarch64|x86_64} SERIAL_LOG [...]')
    failed = False
    for argument in sys.argv[2:]:
        try:
            check(sys.argv[1], argument, browser)
        except (AssertionError, ValueError, OSError) as error:
            print(f'{argument}: FAIL: {error}', file=sys.stderr)
            failed = True
    sys.exit(1 if failed else 0)
