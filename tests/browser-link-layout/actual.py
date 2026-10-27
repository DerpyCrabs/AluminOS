#!/usr/bin/env python3
"""Inspect genuine libc++abi functions in the linked browser kernel; no execution."""
import subprocess
import sys

elf = sys.argv[1]
rows = subprocess.check_output(['llvm-nm', '-S', '--defined-only', elf], text=True)
symbols = {}
for row in rows.splitlines():
    fields = row.split()
    if len(fields) == 4:
        symbols[fields[3]] = (int(fields[0], 16), int(fields[1], 16))
start = symbols['__start___lcxx_override'][0]
stop = symbols['__stop___lcxx_override'][0]
assert symbols['__text_start'][0] <= start < stop <= symbols['__text_end'][0]
for name in ('_Znwm', '_Znam', '_ZnwmSt11align_val_t', '_ZnamSt11align_val_t'):
    address, size = symbols[name]
    assert size > 0 and start <= address < address + size <= stop, (name, address, size)
    print(f'{name}: {address:#x} + {size:#x} inside override range')
headers = subprocess.check_output(['llvm-readelf', '-lW', elf], text=True)
loads = [r.split() for r in headers.splitlines() if r.strip().startswith('LOAD ')]
matches = [r for r in loads if int(r[2], 16) <= start < stop <= int(r[2], 16) + int(r[5], 16)]
assert len(matches) == 1 and matches[0][6:-1] == ['R', 'E'], matches
undefined = subprocess.check_output(['llvm-nm', '--undefined-only', elf], text=True)
assert all(row.split()[0] in ('w', 'v') for row in undefined.splitlines()), undefined
print('Remaining weak hooks:\n' + undefined, end='')
print(f'PASS: genuine override range [{start:#x}, {stop:#x}) in RX; no strong undefined symbols')
