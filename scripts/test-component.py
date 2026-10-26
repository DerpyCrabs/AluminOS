#!/usr/bin/env python3
"""Verify actual component cleanup/restart evidence, or bounded cleanup failure."""
import re
import sys
from pathlib import Path


def verify(text, fatal=False):
    lines = text.splitlines()
    component = [line for line in lines if 'AluminOS: COMPONENT' in line]
    assert component and component[0] == 'AluminOS: COMPONENT begin'
    assert lines.count('AluminOS: COMPONENT begin') == 1
    assert text.index('AluminOS: RAM-FS create/write/read/truncate/remove=ok') < text.index(component[0])
    if fatal:
        assert component == ['AluminOS: COMPONENT begin', 'AluminOS: COMPONENT FATAL recursive-panic']
        assert lines.count('AluminOS: TEST FAIL') == 1
    else:
        assert len(component) == 4 and component[-1] == 'AluminOS: COMPONENT restart=ok'
        baseline = None
        for cycle in (1, 2):
            match = re.fullmatch(r'AluminOS: COMPONENT cycle=' + str(cycle) +
                r' caught=1 drops=3 heap-before=(\d+) heap-after=(\d+) fresh=1 sentinel=1', component[cycle])
            assert match, 'missing exact cleanup and fresh restart evidence'
            before, after = map(int, match.groups())
            assert before == after, 'component allocation leaked'
            assert baseline is None or baseline == before, 'baseline drift between restarts'
            baseline = before
    assert text.index(component[-1]) < text.index('AluminOS: TEST ')


if __name__ == '__main__':
    fatal = sys.argv[1] == 'component-fatal'
    for argument in sys.argv[2:]:
        verify(Path(argument).read_text(errors='replace'), fatal)
        print(f'{argument}: component behavior verified')
