#!/usr/bin/env python3
"""Require the finite native task exercise before display/guest success."""
from pathlib import Path
import sys

EXPECTED = 'AluminOS: THREADS threads=2 yields=2 parks=2 wakes=1 joins=2 reclaimed=4 tls=6 fp=6 restored=true'

def verify(text):
    assert text.endswith('\n'), 'incomplete transcript'
    assert 'FAIL' not in text, 'guest failure'
    lines = text.splitlines()
    records = [line for line in lines if line.startswith('AluminOS: THREADS')]
    assert records == [EXPECTED], 'missing/duplicate/wrong native task evidence'
    for marker in ['AluminOS: DISPLAY ready width=1024 height=768', 'AluminOS: TEST PASS']:
        assert lines.count(marker) == 1, 'missing/duplicate completion'
    assert lines.index(EXPECTED) < lines.index('AluminOS: DISPLAY ready width=1024 height=768') < lines.index('AluminOS: TEST PASS')

def fixtures():
    valid = EXPECTED + '\nAluminOS: DISPLAY ready width=1024 height=768\nAluminOS: TEST PASS\n'
    verify(valid)
    bad = [valid.replace('tls=6', 'tls=5'), valid.replace(EXPECTED+'\n',''), valid+EXPECTED+'\n', valid[:-1], valid.replace('TEST PASS', 'TEST FAIL'), valid.replace(EXPECTED+'\n','')+EXPECTED+'\n']
    for text in bad:
        try: verify(text)
        except AssertionError: pass
        else: raise AssertionError('invalid task evidence admitted')
    print('native thread evidence: positive and six negative fixtures passed')

if __name__ == '__main__':
    if sys.argv[1:] == ['--fixtures']: fixtures()
    else:
        for name in sys.argv[1:]:
            verify(Path(name).read_text())
            print(f'{name}: native task switching/TLS/FP/join evidence verified')
