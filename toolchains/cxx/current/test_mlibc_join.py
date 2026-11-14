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
start = source.index('int thread_join(')
end = source.index('\n}\n', start) + 3
fixture = Path(__file__).with_name('fixtures')/'mlibc-join.cpp'
a.output.mkdir(parents=True, exist_ok=True)
translation = a.output/'join.cpp'
translation.write_text(fixture.read_text().replace('/* JOIN */', source[start:end]))
binary = a.output/'join'
subprocess.run(['c++', '-std=c++20', '-Wall', '-Wextra', '-Werror', str(translation), '-o', str(binary)], check=True)
subprocess.run([str(binary)], check=True, timeout=10)
