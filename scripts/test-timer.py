#!/usr/bin/env python3
"""Require genuine timer arm/cancel/rearm evidence from a completed guest."""
import re
import sys
from pathlib import Path

for argument in sys.argv[1:]:
    text = Path(argument).read_text(errors='replace')
    lines = [line for line in text.splitlines() if line.startswith('AluminOS: TIMER')]
    assert len(lines) == 1, 'missing or duplicate timer evidence'
    match = re.fullmatch(r'AluminOS: TIMER frequency=(\d+) first=1 cancelled=1 second=2 cancel-ticks=(\d+)', lines[0])
    assert match, 'incomplete timer delivery/cancellation evidence'
    frequency, elapsed = map(int, match.groups())
    assert frequency > 0 and elapsed * 100 >= frequency, 'cancellation observation shorter than 10 ms'
    assert text.index('AluminOS: MAPPINGS add/reject/recover/readback=ok') < text.index(lines[0]) < text.index('AluminOS: TEST ')
    print(f'{argument}: timer arm/cancel/rearm verified')
