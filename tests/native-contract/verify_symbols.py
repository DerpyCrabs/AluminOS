"""Read-only comparison of actual browser links, using host LLVM tools."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

old, new, output = map(Path, sys.argv[1:])
def symbols(path):
    lines = subprocess.check_output(['llvm-nm', '--defined-only', '--extern-only', str(path)], text=True)
    return sorted(line.split()[-1] for line in lines.splitlines()
                  if line.split() and line.split()[-1].startswith('aluminos_'))
def strong_undefined(path):
    lines = subprocess.check_output(['llvm-nm', '--undefined-only', str(path)], text=True)
    return [line for line in lines.splitlines() if line.split() and line.split()[0] == 'U']
previous, current = symbols(old), symbols(new)
assert current and previous == current, (set(previous)-set(current), set(current)-set(previous))
assert not strong_undefined(new), strong_undefined(new)
output.write_text(json.dumps({
    'old_elf': str(old), 'old_sha256': hashlib.sha256(old.read_bytes()).hexdigest(),
    'new_elf': str(new), 'new_sha256': hashlib.sha256(new.read_bytes()).hexdigest(),
    'identical_exported_symbols': current, 'strong_undefined': [],
    'scope': 'Symbol identity and link closure only; no guest execution or binary equivalence claim',
}, indent=2)+'\n')
print(f'PASS: {len(current)} identical exported aluminos_ symbols; no strong undefined symbols')
