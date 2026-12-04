#!/usr/bin/env python3
"""Run the pinned mlibc join function with a destructive native release hook."""
import argparse
from pathlib import Path
import subprocess
from mlibc_join import prepare

p = argparse.ArgumentParser()
p.add_argument('--source', type=Path, required=True)
p.add_argument('--output', type=Path, required=True)
a = p.parse_args()
source = prepare(a.source.read_text())
join_start = source.index('int thread_join(')
detach_start = source.index('int thread_detach(', join_start)
detach_end = source.index('\n}\n', detach_start) + 3
fixture = Path(__file__).with_name('fixtures')/'mlibc-join.cpp'
a.output.mkdir(parents=True, exist_ok=True)
translation = a.output/'join.cpp'
translation.write_text(fixture.read_text().replace('/* JOIN */', source[join_start:detach_end]))
assert 'aluminos_thread_v1_release_detached(new_tcb)' in source
binary = a.output/'join'
subprocess.run(['c++', '-std=c++20', '-Wall', '-Wextra', '-Werror', str(translation), '-o', str(binary)], check=True)
subprocess.run([str(binary)], check=True, timeout=10)
