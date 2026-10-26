#!/usr/bin/env python3
"""Require unique completed-guest evidence for both owned runtime vector guards."""
import argparse
import re
from pathlib import Path


def verify(text):
    lines = text.splitlines()

    def unique(prefix):
        found = [(i, line) for i, line in enumerate(lines) if line.startswith(prefix)]
        if len(found) != 1:
            raise ValueError(f'missing or duplicate {prefix} evidence')
        return found[0]

    mapping_i, mapping = unique('AluminOS: MAPPINGS')
    timer_i, timer = unique('AluminOS: TIMER')
    runtime_i, runtime = unique('AluminOS: RUNTIME')
    result_i, result = unique('AluminOS: TEST ')
    if mapping != 'AluminOS: MAPPINGS add/reject/recover/readback=ok':
        raise ValueError('incomplete initial mapping evidence')
    if result != 'AluminOS: TEST PASS':
        raise ValueError('guest did not pass')
    if not mapping_i < timer_i < runtime_i < result_i:
        raise ValueError('runtime evidence out of order')
    prior = re.fullmatch(r'AluminOS: TIMER frequency=([0-9]+) first=1 cancelled=1 second=2 cancel-ticks=([0-9]+)', timer)
    observed = re.fullmatch(r'AluminOS: RUNTIME frequency=([0-9]+) baseline=2 masked=2 first=3 second=4 masked-ticks=([0-9]+) aliases=2 roots=unchanged', runtime)
    if prior is None or observed is None:
        raise ValueError('malformed or incomplete timer/runtime evidence')
    frequency, elapsed = map(int, observed.groups())
    prior_frequency, prior_elapsed = map(int, prior.groups())
    if any(not 0 < n <= (1 << 64) - 1 for n in (frequency, elapsed, prior_frequency, prior_elapsed)):
        raise ValueError('invalid u64 counter evidence')
    if frequency != prior_frequency or prior_elapsed * 100 < frequency:
        raise ValueError('inconsistent initialization timer evidence')
    if elapsed * 50 < frequency:
        raise ValueError('masked pending observation shorter than 20 ms')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('logs', nargs='+', type=Path)
    args = parser.parse_args()
    for path in args.logs:
        try:
            verify(path.read_text(errors='replace'))
        except ValueError as error:
            parser.exit(1, f'{path}: {error}\n')
        print(f'{path}: runtime masked/enabled mappings and timer delivery verified')


if __name__ == '__main__':
    main()
