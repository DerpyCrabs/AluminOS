"""Execute the selected engine's actual image completion and cache-task bodies."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

import prepare

HERE = Path(__file__).resolve().parent
CASES = ('late-success', 'late-error', 'current-success', 'pending-success',
         'pending-error')


def run(source, output, original=False):
    text = source.read_text()
    if hashlib.sha256(text.encode()).hexdigest() != prepare.PIN:
        raise ValueError('exact native image element required')
    if not original:
        text = prepare.patch(text)
    output.mkdir(parents=True, exist_ok=False)
    start = text.index('void HTMLImageElement::add_callbacks_to_image_request(')
    end = text.index('\nvoid HTMLImageElement::did_set_viewport_rect', start)
    method = text[start:end]
    (output / 'method.inc').write_text(method)
    for name in ('main.cpp', 'ports.cpp'):
        (output / name).write_bytes((HERE / 'fixtures' / name).read_bytes())
    command = ['c++', '-std=c++23', '-O0', str(output / 'main.cpp'), '-o', str(output / 'run')]
    with (output / 'compile.log').open('wb') as log:
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    results = []
    for case in CASES:
        result = subprocess.run([str(output / 'run'), case], capture_output=True, timeout=5)
        (output / (case + '.log')).write_bytes(result.stdout + result.stderr)
        results.append(dict(case=case, exit=result.returncode))
    (output / 'result.json').write_text(json.dumps(dict(original=original, source_sha256=prepare.PIN,
        results=results), indent=2) + '\n')
    print(json.dumps(results))
    return any(row['exit'] for row in results)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--original', action='store_true')
    args = parser.parse_args()
    raise SystemExit(run(args.source, args.output.absolute(), args.original))
