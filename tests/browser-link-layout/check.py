#!/usr/bin/env python3
"""Link-only x86 regression for libc++'s executable override range under GC."""
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

script = Path(sys.argv[1]).resolve()
linker = shlex.split(os.environ.get('BROWSER_LAYOUT_LD', 'ld.lld'))
source = '''
.section .text.entry,"ax"
.global _start
_start:
movabs $__start___lcxx_override, %rax
movabs $__stop___lcxx_override, %rdx
ret
.section __lcxx_override,"ax"
.balign 16
.global retained_override
.type retained_override,@function
retained_override: nop
ret
.size retained_override, .-retained_override
.section .text.unreferenced,"ax"
.global discarded_ordinary
 discarded_ordinary: ret
'''
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    (root / 'fixture.s').write_text(source)
    subprocess.run(['clang', '--target=x86_64-none-elf', '-c', str(root / 'fixture.s'), '-o', str(root / 'fixture.o')], check=True)
    subprocess.run(linker + ['--gc-sections', '--no-undefined', '-T', str(script), str(root / 'fixture.o'), '-o', str(root / 'fixture.elf')], check=True)
    rows = subprocess.check_output(['llvm-nm', '--defined-only', str(root / 'fixture.elf')], text=True)
    symbols = {r.split()[2]: int(r.split()[0], 16) for r in rows.splitlines() if len(r.split()) == 3}
    start, stop = [symbols[n] for n in ('__start___lcxx_override', '__stop___lcxx_override')]
    assert start <= symbols['retained_override'] < stop
    assert stop - symbols['retained_override'] == 2
    assert symbols['__text_start'] <= start < stop <= symbols['__text_end']
    assert 'discarded_ordinary' not in symbols, 'ordinary section GC was disabled'
    headers = subprocess.check_output(['llvm-readelf', '-lW', str(root / 'fixture.elf')], text=True)
    loads = [r.split() for r in headers.splitlines() if r.strip().startswith('LOAD ')]
    matches = [r for r in loads if int(r[2], 16) <= start < stop <= int(r[2], 16) + int(r[5], 16)]
    assert len(matches) == 1 and matches[0][6:-1] == ['R', 'E'], matches
    print('PASS: nonempty override function range retained in RX under --gc-sections; ordinary dead code removed')
