#!/usr/bin/env python3
"""Inspect a section-build output on Spark2 without executing target code."""
import json
import hashlib
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import shutil

if socket.gethostname().split('.')[0] != 'spark-a862':
    raise SystemExit('Spark2 only')
out = Path(sys.argv[1]).resolve()
w = Path.home() / 'Projects/AluminOS-cxx-entry'
llvm = w / 'host/usr/lib/llvm-19/bin'
os.environ['LD_LIBRARY_PATH'] = str(w / 'host/usr/lib/aarch64-linux-gnu')
objects = json.loads((out / 'retained-objects.json').read_text())
audit = out / 'audit'
audit.mkdir(exist_ok=True)
shutil.copy2(__file__, out / 'audit-recipe.py')
records = []
for i, x in enumerate(objects):
    obj = audit / (str(i) + '.o')
    obj.write_bytes(subprocess.check_output([str(llvm / 'llvm-ar'), 'p', x['archive'], x['member']]))
    relocs = subprocess.check_output([str(llvm / 'llvm-objdump'), '-r', '--demangle', str(obj)], text=True)
    symbols = subprocess.check_output([str(llvm / 'llvm-readelf'), '-sW', str(obj)], text=True)
    sections = subprocess.check_output([str(llvm / 'llvm-readelf'), '-SW', str(obj)], text=True)
    (audit / (str(i) + '-relocations.txt')).write_text(relocs)
    (audit / (str(i) + '-symbols.txt')).write_text(symbols)
    (audit / (str(i) + '-sections.txt')).write_text(sections)
    live = []
    section = None
    for line in relocs.splitlines():
        m = re.match(r'RELOCATION RECORDS FOR \[(.+)\]:', line)
        if m: section = m[1]
        if section in x['retained_sections'] and re.match(r'^[0-9a-f]+\s+R_', line):
            live.append({'section': section, 'relocation': line})
    text = re.search(r'\[\s*(\d+)\]\s+\.text\s', sections)
    funcs = []
    if text and '.text' in x['retained_sections']:
        for line in symbols.splitlines():
            fields = line.split()
            if len(fields) >= 8 and fields[3] == 'FUNC' and fields[6] == text[1]:
                funcs.append(fields[7])
    records.append({**x, 'audit_index': i, 'coarse_text_functions': funcs, 'live_relocations': live})
    obj.unlink()
(out / 'retained-relocations.json').write_text(json.dumps(records, indent=2) + '\n')
rebuilds = json.loads((out / 'rebuilds.json').read_text())
summary = json.loads((out / 'summary.json').read_text())
checks = []
def ar(*args):
    return subprocess.check_output([str(llvm / 'llvm-ar'), *map(str, args)])
for replacement in summary['replacement_hashes']:
    original = next(x['archive'] for x in rebuilds if Path(x['archive']).name == Path(replacement).name)
    old_members = ar('t', original).decode().splitlines()
    new_members = ar('t', replacement).decode().splitlines()
    assert old_members == new_members, 'Archive member order/list changed'
    changed = {x['member'] for x in rebuilds if x['archive'] == original}
    unchanged = []
    for member in old_members:
        if member in changed:
            continue
        before = hashlib.sha256(ar('p', original, member)).hexdigest()
        after = hashlib.sha256(ar('p', replacement, member)).hexdigest()
        assert before == after, member
        unchanged.append({'member': member, 'sha256': before})
    checks.append({'original': original, 'replacement': replacement,
                   'identical_member_order': True, 'unchanged_members': unchanged})
(out / 'archive-preservation.json').write_text(json.dumps(checks, indent=2) + '\n')
exports = []
for x in rebuilds:
    def definitions(path):
        text = subprocess.check_output([str(llvm / 'llvm-nm'), '--defined-only', '--extern-only', '--format=posix', str(path)], text=True)
        return {line.split()[0] for line in text.splitlines() if line.strip()}
    old = definitions(out / ('original-' + x['member']))
    new = definitions(out / x['member'])
    assert old == new, ('Exported definitions changed', x['member'], old-new, new-old)
    exports.append({'member': x['member'], 'identical_exported_definitions': True, 'count': len(old)})
(out / 'export-preservation.json').write_text(json.dumps(exports, indent=2) + '\n')
originals = json.loads((out / 'original-input-hashes.json').read_text())
for path, expected in {**originals, **summary['replacement_hashes']}.items():
    with Path(path).open('rb') as f:
        assert hashlib.file_digest(f, 'sha256').hexdigest() == expected, path
undefined = (out / 'after-undefined.txt').read_text().splitlines()
assert all(x.startswith('aluminos_libc_v1_') for x in undefined)
lifecycle = [{ 'archive': x['archive'], 'member': x['member'], 'relocations': [r for r in x['live_relocations'] if r['section'].startswith(('.init_array', '.fini_array', '.preinit_array'))]} for x in records]
(out / 'lifecycle-relocations.json').write_text(json.dumps([x for x in lifecycle if x['relocations']], indent=2) + '\n')
(out / 'verification.json').write_text(json.dumps({'archive_preservation': True, 'export_preservation': True,
    'original_and_replacement_hashes_match': True, 'undefined_are_only_personality_imports': True,
    'undefined_count': len(undefined), 'target_code_executed': False}, indent=2) + '\n')
for x in records:
    selected = [r for r in x['live_relocations'] if any(t in r['relocation'] for t in ('sysconf', 'pthread_exit', 'ThreadExit', 'sched_yield', 'getpid', 'pthread_getname', 'vdbg', 'dbgputstr', 'now_realtime', 'fdopen', 'freopen', 'fdto', 'dup2'))]
    if selected:
        print(Path(x['archive']).name, x['member'], 'coarse functions:', len(x['coarse_text_functions']))
        for r in selected: print(' ', r['section'], r['relocation'])
