#!/usr/bin/env python3
"""Run on a build runner against the actual corrected SDK frg headers."""
import argparse
from pathlib import Path
import subprocess

p = argparse.ArgumentParser(description=__doc__)
p.add_argument('--frg', type=Path, required=True)
p.add_argument('--corrected', type=Path, required=True)
p.add_argument('--output', type=Path, required=True)
p.add_argument('--compiler', default='c++')
a = p.parse_args()
a.output.parent.mkdir(parents=True, exist_ok=True)
subprocess.run([a.compiler, '-std=c++23', '-O2', '-pthread', '-I'+str(a.corrected),
                '-I'+str(a.frg), str(Path(__file__).with_name('test-allocator-pools.cpp')),
                '-o', str(a.output)], check=True)
subprocess.run([str(a.output.resolve())], check=True, timeout=20)
