#!/usr/bin/env python3
"""Execute the prepared production timedemo finish function with delayed reporting."""
from pathlib import Path
import subprocess
import sys

source, output = map(Path, sys.argv[1:])
text = (source/'Quake/cl_demo.c').read_text()
start = text.index('static void CL_FinishTimeDemo (void)\n{')
end = text.index('\n}', start)+2
body = text[start:end]
template = Path(__file__).with_name('fixtures').joinpath('measurement-boundary.c').read_text()
output.mkdir(parents=True, exist_ok=True)
c = output/'measurement-boundary.c'
c.write_text(template.replace('/* PRODUCTION_FINISH */', body))
binary = output/'measurement-boundary'
subprocess.run(['cc', '-std=c11', '-Wall', '-Werror', str(c), '-o', str(binary)], check=True)
subprocess.run([str(binary)], check=True)
