#!/usr/bin/env python3
"""Additional C++ evidence gate; the harness separately verifies actual HTTPS."""
from pathlib import Path
import re
import sys

READY = 'AluminOS: DISPLAY ready width=1024 height=768'
PASS = 'AluminOS: TEST PASS'
MESA = 'AluminOS: MESA compiler=nak sm=86 store-variants=3 qmd-version=3 program-address-bits=49 deterministic=true unwind-drops=1 nil=linear-tiled-mips-copy-recovery gpu-executed=false'
VM = 'AluminOS: OWNED-VM mapped=2 protected=ro-rw unmapped=2 reclaimed=2 reused=2'
PATTERN = re.compile(r'AluminOS: CXX entry=0 constructors=([1-9][0-9]{0,19}) tls=([1-9][0-9]{0,19}) thread=([1-9][0-9]{0,19}) returned=true')


def verify(text, mesa=False):
    assert text.endswith('\n') and 'FAIL' not in text, 'incomplete/failed transcript'
    lines = text.splitlines()
    records = [(i, line) for i, line in enumerate(lines) if 'CXX' in line]
    assert len(records) == 1, 'missing/duplicate CXX evidence'
    index, record = records[0]
    match = PATTERN.fullmatch(record)
    assert match and all(0 < int(n) <= (1 << 64) - 1 for n in match.groups()), 'invalid CXX evidence'
    assert lines.count(READY) == lines.count(PASS) == 1, 'missing/duplicate completion'
    https = [(i, line) for i, line in enumerate(lines) if 'HTTPS' in line]
    assert len(https) == 1 and re.fullmatch(r'AluminOS: HTTPS verified host=aluminos\.test path=/aluminos nonce=[0-9a-f]{32}', https[0][1]), 'missing/invalid HTTPS evidence'
    assert https[0][0] < index < lines.index(READY) < lines.index(PASS), 'out-of-order completion'
    vm = [(i,line) for i,line in enumerate(lines) if 'OWNED-VM' in line]
    assert len(vm) == 1 and vm[0][1] == VM, 'missing/invalid owned mapping evidence'
    assert https[0][0] < vm[0][0] < index, 'out-of-order mapping evidence'
    compiler = [(i, line) for i, line in enumerate(lines) if 'MESA' in line]
    if mesa:
        assert len(compiler) == 1 and compiler[0][1] == MESA, 'missing/invalid Mesa compiler evidence'
        assert vm[0][0] < compiler[0][0] < index, 'out-of-order Mesa compiler evidence'
    else:
        assert not compiler, 'unexpected Mesa compiler image'


def fixtures():
    record = 'AluminOS: CXX entry=0 constructors=8 tls=572 thread=1 returned=true'
    https = 'AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce=' + '0' * 32
    valid = '\n'.join([https, VM, record, READY, PASS, ''])
    verify(valid)
    mesa_valid = valid.replace(record, MESA + '\n' + record)
    verify(mesa_valid, mesa=True)
    for text in [valid, mesa_valid + MESA + '\n', mesa_valid.replace('unwind-drops=1', 'unwind-drops=0'), mesa_valid.replace('nil=linear-tiled-mips-copy-recovery ', ''),
                 mesa_valid.replace('gpu-executed=false', 'gpu-executed=true'), mesa_valid.replace('qmd-version=3', 'qmd-version=0'), valid + MESA + '\n']:
        try: verify(text, mesa=True)
        except AssertionError: pass
        else: raise AssertionError('invalid Mesa compiler evidence admitted')
    verify(valid.replace('constructors=8 tls=572 thread=1', 'constructors=1 tls=1 thread=18446744073709551615'))
    bad = [valid[:-1], valid.replace(record+'\n', ''), valid+record+'\n', valid.replace(record, 'prefix '+record), valid.replace('returned=true', 'returned=false'), valid.replace('entry=0', 'entry=1'), valid.replace('TEST PASS', 'TEST FAIL'), valid.replace(record+'\n', '')+record+'\n', valid.replace(https+'\n', ''), valid.replace(https+'\n', '').replace(READY, https+'\n'+READY)]
    bad.extend([valid.replace(VM+'\n',''), valid+VM+'\n', valid.replace('reclaimed=2','reclaimed=0'), valid.replace(VM+'\n','')+VM+'\n'])
    for field, value in [('constructors', '8'), ('tls', '572'), ('thread', '1')]:
        for replacement in ['0', '-1', '01', '18446744073709551616']:
            bad.append(valid.replace(f'{field}={value}', f'{field}={replacement}'))
    for text in bad:
        try:
            verify(text)
        except AssertionError:
            pass
        else:
            raise AssertionError('invalid CXX evidence admitted')
    print(f'CXX evidence: three positive and {len(bad) + 7} negative fixtures passed')


if __name__ == '__main__':
    if sys.argv[1:] == ['--fixtures']:
        fixtures()
    else:
        if len(sys.argv) < 2:
            raise SystemExit('usage: test-cxx.py SERIAL.log | --fixtures')
        mesa = '--mesa' in sys.argv[1:]
        for name in [arg for arg in sys.argv[1:] if arg != '--mesa']:
            verify(Path(name).read_text(), mesa=mesa)
            print(f'{name}: native CXX completion verified')
