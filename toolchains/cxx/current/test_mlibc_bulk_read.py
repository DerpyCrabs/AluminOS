#!/usr/bin/env python3
"""Execute actual mlibc stream methods with an in-memory I/O backend on a runner.

This covers stream buffering, not libc locking or native syscall dispatch;
the real vkQuake VM exercises those boundaries.
"""
import argparse
import json
from pathlib import Path
import subprocess


def methods(source):
    text = source.read_text()
    result = []
    for name in ('read', 'write', 'unget', 'tell', 'seek', 'purge', '_write_back', '_reset'):
        start = text.index(('void' if name=='purge' else 'int') + ' abstract_file::' + name + '(')
        end = text.index('\n}\n', start) + 3
        result.append(text[start:end])
    marker='bool fd_file::allows_seek_refill()'
    if marker in text:
        start=text.index(marker);end=text.index('\n}\n',start)+3
        result.append(text[start:end])
    else:
        result.append('bool fd_file::allows_seek_refill(){return false;}')
    return '\n'.join(result)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ('source', 'corrected', 'output'):
        p.add_argument('--' + name, type=Path, required=True)
    p.add_argument('--compiler', default='c++')
    a = p.parse_args()
    a.output.mkdir(parents=True, exist_ok=True)
    template = Path(__file__).with_name('test-mlibc-bulk-read.cpp').read_text()
    results = []
    for version, source in (('control', a.source), ('corrected', a.corrected)):
        translation = a.output / (version + '.cpp')
        translation.write_text(template.replace('// ACTUAL_MLIBC_METHODS', methods(source)))
        binary = a.output / version
        subprocess.run([a.compiler, '-std=c++20', '-O2', str(translation), '-o', str(binary)], check=True)
        for mode in ('semantics', 'bulk', 'unget-eof', 'unget-error', 'write', 'seek', 'seek-refill', 'seek-capability'):
            run = subprocess.run([str(binary.resolve()), mode], capture_output=True, text=True, timeout=10)
            # The old method is semantically valid in these cases but cannot
            # satisfy the direct-read contract. Reject an ineffective patch.
            expected = 1 if version == 'control' and mode != 'semantics' else 0
            results.append(dict(version=version, mode=mode, status=run.returncode,
                                expected=expected, stdout=run.stdout, stderr=run.stderr))
            (a.output / 'results.json').write_text(json.dumps(results, indent=2) + '\n')
            if run.returncode != expected:
                raise RuntimeError(str(results[-1]))


if __name__ == '__main__':
    main()
