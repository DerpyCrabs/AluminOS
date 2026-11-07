#!/usr/bin/env python3
"""Run guest evidence validators in one process, reading the transcript once."""
import argparse
import importlib.util
import json
from pathlib import Path
import time

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), ROOT/'scripts'/f'test-{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def verify(arch, case, serial, browser=False, takeover=True, smp_browser=False):
    serial = Path(serial)
    text = serial.read_text(errors='replace')
    checks = [('boot-state', lambda m: m.verify(arch, text, browser))]
    if takeover: checks.append(('memory-takeover', lambda m: m.verify(arch, text, browser, smp_browser,
        native_cxx=arch == 'x86_64' and case in ('cxx', 'cxx-ext4', 'git-ext4', 'profile-ext4'),
        large_browser=arch == 'x86_64' and case in ('browser-ext4','browser-google'))))
    if case in ('pass', 'fail', 'component-fatal', 'display', 'input', 'threads', 'text'):
        checks += [('filesystem', lambda m: m.verify(text)), ('component', lambda m: m.verify(text, case == 'component-fatal'))]
    if case in ('pass', 'fail', 'display', 'input', 'threads', 'text'):
        checks += [(name, lambda m: m.verify(text)) for name in ('frames', 'timer')]
    if case in ('pass', 'display', 'input', 'threads', 'text'):
        checks += [(name, lambda m: m.verify(text)) for name in ('runtime', 'acpi-runtime')]
    if case == 'threads': checks.append(('threads', lambda m: m.verify(text)))
    results = []
    for name, run in checks:
        start = time.monotonic()
        try:
            run(load(name))
            results.append({'check':name, 'success':True, 'seconds':time.monotonic()-start})
        except Exception as error:
            results.append({'check':name, 'success':False, 'seconds':time.monotonic()-start,
                            'error':f'{type(error).__name__}: {error}'})
    (serial.parent/'validation.json').write_text(json.dumps({'version':1,'arch':arch,'case':case,'checks':results}, indent=2)+'\n')
    for row in results:
        print(f'{serial}: {row["check"]}: ' + ('verified' if row['success'] else row['error']))
    if any(not row['success'] for row in results): raise ValueError('guest evidence validation failed; see validation.json')
    return results


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('arch', choices=['aarch64', 'x86_64'])
    parser.add_argument('case')
    parser.add_argument('serial', type=Path)
    parser.add_argument('--browser', action='store_true')
    parser.add_argument('--no-takeover', action='store_true')
    parser.add_argument('--smp-browser', action='store_true')
    args = parser.parse_args()
    verify(args.arch, args.case, args.serial, args.browser, not args.no_takeover, args.smp_browser)
