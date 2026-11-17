#!/usr/bin/env python3
"""Execute the pinned condition-variable protocol against real host futexes."""
import argparse
import os
from pathlib import Path
import subprocess
p=argparse.ArgumentParser()
p.add_argument('--source',type=Path,required=True)
p.add_argument('--output',type=Path,required=True)
a=p.parse_args()
source=a.source.read_text()
start=source.index('int thread_cond_signal(')
end=source.index('\nint thread_key_create(',start)
body=source[start:end]
for name in ('thread_cond_signal','thread_cond_broadcast','thread_cond_timedwait'):
    if body.count('int '+name+'(')!=1:raise ValueError('mlibc condition source changed')
a.output.mkdir(parents=True,exist_ok=True)
translation=a.output/'condition.cpp'
translation.write_text((Path(__file__).with_name('fixtures')/'mlibc-condition.cpp').read_text().replace('/* CONDITION */',body))
binary=a.output/'condition'
subprocess.run([os.environ.get('CXX','c++'),'-std=c++20','-pthread','-Wall','-Wextra','-Werror',str(translation),'-o',str(binary)],check=True)
subprocess.run([str(binary)],check=True,timeout=20)
