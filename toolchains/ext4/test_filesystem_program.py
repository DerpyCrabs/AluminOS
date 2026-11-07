#!/usr/bin/env python3
"""Build and run the standard-C workload reference on a disposable directory.

This verifies the workload/oracle, not native mlibc, ext4, or crash recovery.
The native entry is the same source without ALUMINOS_HOST_REFERENCE.
Runner dependency: SQLite development headers/library (Debian libsqlite3-dev).
"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def run(output):
    output = output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    source = Path(__file__).with_name('filesystem_program.c').resolve()
    binary = output / 'filesystem-program'
    compile_command = [os.environ.get('CC', 'cc'), '-std=c11', '-Wall', '-Wextra',
                       '-Werror', '-O2', '-DALUMINOS_HOST_REFERENCE', str(source), '-lsqlite3', '-o', str(binary)]
    command = [str(binary), str(output / 'work')]
    receipt = {'source_sha256': hashlib.sha256(source.read_bytes()).hexdigest(),
               'compile': compile_command, 'run': command, 'passed': False,
               'scope': 'host C workload reference; not native mlibc/ext4 acceptance'}
    try:
        for name, argv in [('compile', compile_command), ('run', command)]:
            with (output / (name + '.log')).open('wb') as log:
                subprocess.run(argv, stdout=log, stderr=subprocess.STDOUT, check=True)
        if (output / 'work').exists():
            raise RuntimeError('workload left its directory behind')
        receipt['passed'] = True
    finally:
        (output / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')


if __name__ == '__main__':
    run(Path(sys.argv[1]))
