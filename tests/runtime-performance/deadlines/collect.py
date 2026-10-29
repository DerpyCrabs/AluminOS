#!/usr/bin/env python3
"""Retain compact, checked real-guest deadline results; never synthesize samples."""
import argparse
import hashlib
import json
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('serial', type=Path)
p.add_argument('output', type=Path)
p.add_argument('--stage', required=True)
p.add_argument('--remote-guest', required=True)
p.add_argument('--halt-poll-ns', type=int, required=True)
a = p.parse_args()
raw = a.serial.read_bytes()
lines = raw.decode().splitlines()
assert lines.count('AluminOS: DEADLINE PASS samples=600000 owner=0 producer=1 early=0') == 1
assert lines.count('AluminOS: TEST PASS') == 1
assert not any('FAIL' in line or 'panic' in line for line in lines)
rows = []
for line in lines:
    if not line.startswith('AluminOS: DEADLINE kind='):
        continue
    fields = dict(part.split('=', 1) for part in line.split()[2:])
    kind = fields.pop('kind')
    row = dict(kind=kind, **{key: int(value) for key, value in fields.items()})
    assert row['n'] == 100_000
    for prefix in ('elapsed', 'late'):
        assert 0 <= row[f'{prefix}-p50'] <= row[f'{prefix}-p99'] <= row[f'{prefix}-max']
    assert row['late-max'] <= row['late-total'] <= row['n'] * row['late-max']
    rows.append(row)
assert [(r['kind'], r['us']) for r in rows] == [('timer', n) for n in (0, 50, 200, 1000, 5000)] + [('remote', 0)]
assert rows[-1]['wfi'] >= 100_000 and rows[-1]['sgi'] > 0
record = dict(stage=a.stage, units='nanoseconds except requested us', samples=600_000,
    remote_guest=a.remote_guest, serial_sha256=hashlib.sha256(raw).hexdigest(),
    halt_poll_ns=a.halt_poll_ns, owner_cpu=0, producer_cpu=1, vcpus=4,
    host_vcpu_cores=[5,6,7,8], host_helper_core=9, memory_mib=512,
    rows=rows, wfi_accounting=[line for line in lines if line.startswith('AluminOS: WFI ')],
    spin_accounting=[line for line in lines if line.startswith('AluminOS: SPIN ')],
    ap_qualification=[line for line in lines if line.startswith('AluminOS: DEADLINE-AP ')],
    limits=['empirical maxima, not hard real-time bounds',
            'idle publication does not establish host descheduling before remote send',
            'guest timer/SGI counts are not host KVM exit counts'])
a.output.write_text(json.dumps(record, indent=2)+'\n')
print(f'{a.stage}: 600000 callbacks verified; {a.output}')
