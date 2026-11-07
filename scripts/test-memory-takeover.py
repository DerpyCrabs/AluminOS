#!/usr/bin/env python3
"""Require a post-switch whole-tree proof record, not a boot-time intent marker."""
import re
import sys
from pathlib import Path

def verify(arch, text, browser=False, smp_browser=False, native_cxx=False, large_browser=False):
    proof=re.findall(r'AluminOS: OWNED-MEMORY roots=(\d+) tables=(\d+) leaves=(\d+) page-size=4096',text)
    assert len(proof)==1, 'missing or duplicate owned-memory proof'
    roots,tables,leaves=map(int,proof[0])
    assert roots==({'aarch64':2,'x86_64':1}[arch])
    if smp_browser:
        assert browser and arch=='x86_64'
        assert 'AluminOS: SMP-HOST STARTED cpus=4 ' in text
    if native_cxx:
        assert arch == 'x86_64' and not browser and not smp_browser
    if large_browser:
        assert browser and arch == 'x86_64' and not native_cxx
    assert roots<tables<=(8192 if smp_browser or large_browser else 1024 if native_cxx else 512) and leaves>0
    assert text.count('AluminOS: ACPI reread checksum=ok')==1
    boundary = 'AluminOS: BROWSER entry-result=0 startup=ready' if browser else 'AluminOS: TEST '
    if browser:
        assert text.count(boundary) == 1 and boundary + '\n' in text, 'missing or duplicate browser startup'
        assert 'AluminOS: TEST FAIL' not in text, 'guest failure'
    assert text.index('AluminOS: OWNED-MEMORY ')<text.index('AluminOS: ACPI reread checksum=ok')<text.index(boundary)
    assert 'AluminOS: MEMORY ERROR' not in text

def check(arch, path, browser=False, smp_browser=False):
    text = Path(path).read_text(errors="replace")
    verify(arch, text, browser, smp_browser)
    print(f"{path}: memory-takeover evidence verified ({arch})")


if __name__=='__main__':
    smp_browser = '--smp-browser' in sys.argv
    if smp_browser: sys.argv.remove('--smp-browser')
    browser = len(sys.argv) > 1 and sys.argv[1] == '--browser'
    if browser: del sys.argv[1]
    if len(sys.argv)<3 or sys.argv[1] not in ('aarch64','x86_64'):
        sys.exit('usage: test-memory-takeover.py ARCH SERIAL_LOG [...]')
    for path in sys.argv[2:]:
        check(sys.argv[1],path,browser,smp_browser)
